## Why

On the Lewes Protocol (LP) data path a service provider can only answer a client that names its own address in the request, a stop-gap left by the service providers change (#7458), so a client cannot stay anonymous to the provider it uses and an LP client cannot reply to another without knowing where it is. Classic reply SURBs do not carry over: they hand every hop's payload key seed to whoever holds them, assume the gateway is the last hop, are supplied on request with no limit on what one request can draw, and lean on acknowledgements and retransmission that LP does not have. This change gives the LP data path reply SURBs of its own, built on the single-seed SURBs of sphinx-packet 0.8 and supplied by the anonymous side on its own terms.

## What Changes

Two roles are used throughout. Alice is the anonymous client: she builds SURBs, hands them over and is the only one who can read a reply. Bob holds her SURBs and spends one per reply packet; he is a service provider or another LP client, and he may be malicious.

- Single-seed reply SURBs (sphinx version 260) on the LP data path. Alice builds each over a 5-hop route that ends at herself, with a random non-zero identifier, and keeps the recovery material. Bob receives 368 bytes per SURB: the sphinx header, one payload key seed and the first hop's node id. Replies are protected by the seed only, with no separate reply key and no digest prefix.
- SURBs travel in batches that fill one sphinx packet (6 at the standard MTU). A batch carries the epoch id and key rotation id of the topology it was built from, and a batch number that counts up per conversation.
- LP gets its own message types on the LP path in place of `NymMessage`: plain data, Alice's data carrying her sender tag, and a batch carrying her sender tag. A batch always travels alone, never on a data message. A reply is plain data. The classic message formats are untouched.
- A conversation is a recipient: Alice keeps one sender tag per recipient for the life of the client process.
- Bob takes one SURB per emitted reply packet at the routing security stage. The same step writes his status in front of the chunk of every reply packet: how many SURBs he holds for the tag, how many more he wants, and the highest batch number he has received. Reply packets are the same size on the wire as forward packets.
- Supply is led by Alice. She keeps a level per conversation (the stock she aims to keep at Bob) and her own count of what he holds, sets that count from every status she receives, and issues whole batches whenever the count is a batch below the level, up to a ceiling of 264 SURBs and at most one ceiling's worth per conversation per second. A conversation starts with an opener of 3 batches and gets a top-up once per epoch.
- When Bob has no SURBs he cannot say so, so Alice pushes on silence: one batch 10 s after the first data of hers that no reply has followed, then one at doubling waits up to 60 s until he is heard; and a run of 5 single batches when replies were arriving and then stop.
- A conversation is supplied only while it is active: application data sent to the recipient, or a reply packet from it recovered, within the idle timeout (one epoch).
- SURBs are bound to the epoch they were built in and stay usable for an overlap of about 10 minutes after an epoch change. Bob keeps one pile per epoch per tag and follows four rules for which pile to use and when to drop one; Alice drops recovery material at the end of its epoch plus the overlap plus one minute.
- Bob's store: a cap per tag (264 SURBs), a holding queue per tag for reply packets waiting for a SURB (264 packets, each dropped after 60 s, new ones dropped when it is full), and two byte caps, one over the store's piles and one over the holding queues, which the routing security stage keeps (512 MiB each per embedded provider, 64 MiB each for a client). Held SURBs are kept in memory only.
- Receiving a reply: Alice tells a reply from a forward packet by the final-hop identifier, recovers the plaintext with the recovery material, applies the status, and hands the chunk to the reassembly forward traffic uses, which is left as it is.
- What the client hands the application changes from bare bytes to data together with the sender tag it carried, if any: Bob's application gets Alice's tag, and a reply or plain data has none.
- The SDK's classic-shaped calls are mapped onto LP: it carries a message with reply SURBs (`InputMessage::Anonymous`, whose `reply_surbs` is ignored on LP) and a reply to a sender tag (`InputMessage::Reply`), both of which it refuses over LP today, so that an application built on it can still be answered by a provider once the explicit-address path is gone.
- **BREAKING** (service providers on LP): a provider answers only through SURBs. The explicit-address reply path (`ReplyTarget::Recipient`, the network requester's `MixnetAddress::new_lewes`) is removed, and a request that arrives over LP is delivered to the provider with its sender tag.
- **BREAKING** (LP payload format): the content of an LP sphinx payload changes for forward packets (the new message types) and gains reply packets, so LP clients and embedded providers built before this change cannot exchange data with ones built after it.
- Pipeline changes in `nym-lp-data`: the routing security stage may hold a chunk and emit it later, is called on every tick with the tick's time, and its overhead depends on the message's destination, so one pipeline type chunks a message to a recipient at 2407 bytes and one to a sender tag at 2399. The client unwrapping trait's output becomes an associated type.
- The client's outbound direction keeps one pipeline of its own for messages to a sender tag, beside the worker pool's clones for messages to a recipient, and the pool builds batches as jobs of the same workers as data, from a queue of their own that the workers take from first.
- The chunking stage reports how much of a message one chunk holds, which is where the batch size and the defaults computed from it come from when a client or a provider starts. It pads and unpads an LP message's own bytes, so no classic message type is left on the LP path; today's fragmentation and reassembly are otherwise left as they are.
- No configuration: Alice's and Bob's values take their computed defaults, and the byte caps are constants.
- Not in this change: reliability for replies (it comes with KCP), a check that catches a Bob who under-reports what he holds, keeping a provider's held SURBs across a restart, SURBs built ahead of an epoch change, cover traffic.
- Explicit follow-ups, cut so that this change delivers an existing message sent over LP with SURBs and kept supplied (design, Follow-ups): hardening reassembly on LP (conversations kept apart, incomplete messages dropped after about 60 s, a bound per conversation), which belongs to the replacement of today's chunking; an explicit close of a conversation; LP's own calls and types in the SDK, with the recipient who replied; settings for Alice's and Bob's values.

## Capabilities

### New Capabilities

- `lp-reply-surbs`: what a reply SURB on LP is and what travels: the SURB as Alice builds it and as Bob receives it, batches, the LP message types, the status and the layout of a reply packet, the two chunk sizes, and the binding of a SURB to an epoch with the overlap both sides share.
- `lp-reply-surb-supply`: Alice's side: conversations and sender tags, the recovery store and its expiry, the count and its re-basing on every status, the level, the ceiling and the issue-rate cap, the opener, the epoch top-up, the silence pushes, the idle timeout, how a reply is received, what she holds in memory against a malicious Bob, and how her values get their defaults.
- `lp-reply-surb-store`: Bob's side: the per-tag store with one pile per epoch and the rules for using and dropping piles, taking a SURB per reply packet and writing the status, the holding queue, the per-tag cap and the store's byte cap with its drop order, held SURBs living in memory only, how his values get their defaults, and service providers on LP answering only through SURBs.

### Modified Capabilities

None. No existing spec covers the LP data path or the providers on it.

## Impact

- `nym-lp-data`: the `Chunking`, `RoutingSecurity` and `ClientUnwrappingPipeline` traits, `ClientWrappingPipeline::process` and `chunk_size`, the composed pipeline and the no-op helper.
- `nym-client-core`, LP module: the outbound and inbound pipelines, `ClientOutbound`, the worker pool, inbound `process`, the LP client's input and output, and new modules for Alice's supply and recovery store and for Bob's per-tag store (the latter shared with the providers).
- `nym-sphinx`: a builder for a single-seed SURB over an LP route beside `prepare_chunk_for_lp`. `nym-sphinx-anonymous-replies`: the reply SURB as an LP sender holds it, with its encoding.
- `nym-service-providers-common` (the LP pipelines and `SpOutbound`), the IP packet router and the network requester (reply paths).
- `nym-sdk`: the mapping of input messages onto LP and of what is received from it.
- `sphinx-packet`: a patch release of 0.8 that lets Alice take the header and seed out of the SURB she built, which has no accessor for them today. It is the first piece of work, since it lives in another repository, and the workspace pin moves to it.
- Wire compatibility: LP clients and nodes hosting providers are upgraded together, with no compatibility window. The classic mixnet path, node-to-node forwarding, the contracts and nym-api are not touched.
- Cost to Alice: five key exchanges per SURB built and about one batch packet upstream for every six reply packets, more under loss.
- Memory: up to about 97 KB of SURBs and 633 KB of waiting packets per tag at Bob, within his two byte caps; at Alice 96 bytes of recovery material per outstanding SURB, kept until its epoch plus the overlap.
- Nothing is left open: the design settles each of its open questions, the comment on nym-kcp's defaults included, which went in with this change.
