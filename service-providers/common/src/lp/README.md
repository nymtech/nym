# A service provider on the Lewes Protocol

What a provider embedded in a nym-node uses instead of a mixnet client: a pipeline pair that peels what arrives and wraps what it sends, exchanging sphinx with its node over channels rather than a socket.

A standalone provider has none of this. Each provider has one entry point per case - `run_standalone()` and `run_embedded(EmbeddedSetup)` - so whoever starts it says which. An embedded provider gets both paths from its node (`../embedded.rs`): `EmbeddedSetup { lp, legacy }`, the LP channels and, for now, the legacy transceiver its mixnet client is built with.

## The channels

```text
                          NR / IPR loop
                                 │    ProviderLink  ← the provider's side
  inbound: ReconstructedMessage ▼│    ▲ outbound: ServiceProviderReply
        (plaintext + sender tag) │    │      (plaintext + sender tag)
                    ───────────────────── tokio::mpsc, PROVIDER_CHANNEL_BUFFER
                                 │
                 SpInbound ──────┴────── SpOutbound     (blocking threads, not tasks)
                 N workers               one scheduler
              SpInboundPipeline        SpOutboundPipeline
                                 │
              from_node ▼        │    ▲ to_node
        (wrapped packets)        │    │      (LpFrame)
   crossbeam, one per provider    tokio::mpsc, shared by every provider
                                 │
                       the node's LP data plane
```

Below the pipelines the node and the provider exchange two kinds of thing, each on its own kind of channel:

- **Sphinx to one provider** - `provider_input_channel()`, one per provider. Synchronous, because only blocking threads touch it: the node's data workers write it, the provider's peeling workers read it. Multi-consumer, so each of those workers pulls its next packet straight from it.
- **Frames from every provider** - `provider_output_channel(providers)`, one for the whole node, each provider holding a clone of the sender. A tokio channel, because the node's end is read by the LP data handler's async event loop; the providers' ends are blocking tick loops that only ever `try_send`, which needs no runtime. Sized so each provider keeps the depth a channel of its own would give it - but shared, so one that floods it crowds out the others.

Every writer only ever `try_`s: a full channel drops, as the socket does. Above the pipelines the channels are tokio, because the provider's loop is async.

> **Here be dragons:** nothing on this path pushes back on the provider. One that bursts - a network requester proxying a fast download - overruns the output channel, then the node's workers and its egress, and what does not fit is dropped. Before any of that, replies that outpace the reply SURBs their client sends wait in their sender tag's holding queue, and past its bound (264 packets at the defaults) each new one is dropped. Legacy is paced by lane queue lengths; LP is not, until there are LP clients to tune against.

## Which end is where

Names follow one vocabulary: the host is the **node**, directions are `to_` / `from_`.

| Channel | End | Carries | Held by |
|---|---|---|---|
| provider input | `ProviderInputSender` | wrapped packets (`Vec<u8>`) | the node: `StartedServiceProvider::lp_to_provider`, indexed in `EmbeddedServiceProviders` and written through `deliver_sp_payload` |
| | `ProviderInputReceiver` | | `EmbeddedLp::from_node`, then `SpInbound` - one clone per worker |
| provider output | `ProviderOutputSender` | `LpFrame` | `EmbeddedLp::to_node`, then `SpOutbound` - one clone per provider |
| | `ProviderOutputReceiver` | | the node's LP data handler, as `from_providers`, fed into `WorkerJob::Local` |
| `ProviderLink` | `inbound` | `ReconstructedMessage` - plaintext + sender tag | the provider's loop |
| | `outbound` | `ServiceProviderReply` - plaintext + the sender tag it answers | the provider's loop |

`ProviderLink` has no counterpart struct: the pipelines' side of it stays inside `SpLpDataSetup` and nothing hands it out.

`ServiceProviderBeingBuilt::new` (in the gateway crate) opens both paths for a provider, so the two ends of each always match: the legacy transceiver through `SpMessageRouterBuilder`, and the LP path by calling `provider_input_channel()` and cloning the node's shared output sender into the provider's `EmbeddedLp`.

## What the pipelines do

**Inbound** (`handler/pipeline/inbound.rs`) - no framing to strip and no crypto to undo, because the node already did both: peel the final sphinx layer with the provider's own x25519 key, read the payload frame inside, reassemble fragments, hand over plaintext with the sender tag it carried. A batch of reply SURBs is filed into the provider's store through the reply SURB controller rather than handed over. Nothing of the legacy delivery machinery is involved - no `ReceivedMessagesBuffer`, no `PacketRouter`.

It runs on a pool, because peeling is the expensive half - an x25519 operation and an AEAD open per packet - and packets are independent. `inbound_workers` threads pull straight from the node's channel, so a packet goes to whichever is free. Each worker holds a *clone* of the pipeline; what the clones share is the reassembler and the reply SURB controller, each locking what it guards, so whichever worker receives a message's last fragment completes it. Messages can reach the provider out of order - they already could, since LP has no reliability and datagrams arrive as they arrive.

**Outbound** (`handler/pipeline/outbound.rs`) - chunk the reply, frame each chunk as reply data on one of the reply SURBs held for its sender tag (the client's payload framing stage, shared), build the reply packet on that SURB, emit **one whole `LpFrame` per packet**. It does not fragment: a client splits a sphinx packet across two frames to fit an MTU, and this frame never meets a wire. The node fragments on egress, because it is the one that does.

No pool here. This direction is not a stream of independent jobs but a scheduler - a 1ms tick and a release buffer. Each tick first makes the reply SURB controller's one call, so the store follows the epoch. A reply that finds no SURB for its tag waits in the pipeline and leaves on a later tick, once a batch has arrived; the reliability and cover-traffic stages still to come need the same. Sharding it would give N partial buffers and a fuzzier notion of "due"; when those stages land, the buffer wants one owner more than it wants parallelism. The tick loop ends once the provider drops its side.

> Its `frame_payload_size()` must still come out at the real client's, `MAX_FRAME_PAYLOAD_SIZE` (the datagram budget less `EncryptedLpPacket::OVERHEAD` and `LpFrameHeader::SIZE`), even though nothing here is MTU-bound: every size it frames and chunks at derives from it, and getting it wrong makes this provider emit sphinx packets of a visibly different size from every other client on the network.

## The seam, and `RequestPath`

`ProviderLink` is where the transport stops, and it looks to the provider much like the mixnet client: a `ReconstructedMessage` in, and a reply out to the sender tag it carried. What a provider does with it is its own, and is the same code whichever transport delivered it.

The reply still has to leave the way its request arrived, and plaintext cannot say which way that was - so the **loop tags it**, which is free, because a `select!` arm already knows which channel it read from: `RequestPath::Legacy` at the mixnet client's arm, `RequestPath::Lp` at the LP one. From there the path travels through `ServiceProvider::on_request` and `handle_provider_data_request` to whatever sends the reply. That is what lets one provider serve both transports at once.

A reply over LP goes to the sender tag its request carried, through the reply SURBs that client sent: the provider's store keeps them per tag, and the outbound pipeline's payload framing stage takes one per packet. A provider never replies over LP to an address named in a request - the network requester ignores a socks5 `return_address` there - so a request that carries no sender tag cannot be answered over LP. The store, and the replies waiting in the pipeline for a SURB, are in memory only: after a restart a provider holds no SURBs, and a client that gets no reply pushes a batch about 10 s later.

## Files

| | |
|---|---|
| `../embedded.rs` | `EmbeddedSetup`, `EmbeddedLp`, the channel types and `provider_input_channel` / `provider_output_channel` - everything the node gives a provider |
| `mod.rs` | `start_lp_data_plane`, which starts a provider's pipelines from its `EmbeddedLp`, and `build_pipelines`, which builds the pair over one reply SURB controller and returns the three as `SpPipelines`, for the tests as well |
| `handler/mod.rs` | `SpLpDataSetup` (built, then started), `ProviderLink` |
| `handler/inbound.rs` | the pool of peeling workers |
| `handler/outbound.rs` | the 1ms tick, release buffer, `ServiceProviderReply` |
| `handler/pipeline/` | the two pipelines, and their tests against a client's pipeline |
