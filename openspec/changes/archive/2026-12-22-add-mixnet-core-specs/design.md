## Context

No spec defined the Sphinx packet format, client cover traffic or the mix-node delay. These specs describe the code as it is, including its limits. This document says what the specs do not promise. The code of the `sphinx-packet` crate (pinned to 0.8.0) is not in this repository, so facts from it name the crate.

## Decisions

- **The specs describe the code.** A requirement states what the code does, with its conditions. Where a setting removes a protection, the requirement names the setting. Where a comment and the code disagree, the spec follows the code, and "Findings for the code owners" lists the difference.
- **The threat-model links are for the threat-model owner to review.** They are in `documentation/docs/.nym-codex/edges.json`. Each `mitigates` edge to V2 concerns packets on network links, against L3L and L3G. It does not concern the arrival times that L2 observes, because mixing does not hide those. No requirement links to P2. The link for the replay requirement is `mitigates` V2, because a replay is an active tracing attack on links.
- **Markers link the code and the tests.** `documentation/TRACEY.md` explains them.

## What each party sees

This table uses the default configuration of a client, in mixnet mode.

| Party | Sees | Does not see |
|---|---|---|
| Entry gateway | The client's IP address, and each packet the client sends, with its size class and time | The route after the layer 1 mix, the destination, the hop delays, the payload |
| A mix | The previous hop (from the TCP connection), the next hop, the delay for its own hop, and the size class | The other hops, the sender, the destination, the payload |
| Egress gateway | The recipient address, the message encrypted to the recipient and its size class, and the acknowledgement it forwards. An all-zero recipient address shows that the packet is a drop cover packet | The sender, the earlier hops, the plaintext of the message. It cannot tell a loop cover packet from a real one |
| L2, the destination | Each message, and the address of the egress gateway | The client's IP address. With a SURB, it holds each hop's payload key seed of the reply route (see below) |
| L3L, local network observer | Packets on the client's access link: their times, size classes and count | Whether a packet is real or cover, while both cover streams run |
| L3G, global network observer | Packets on all links, their times and size classes | With certainty, which input of a mix matches which output, while the mixes delay. With a 15 ms mean delay and little traffic, a statistical match is possible. Which packets are cover |

## When a protection is absent

These are the conditions in the code under which a property that the specs support does not hold. Each row that names a spec in the Where column is a fact in a requirement of that spec.

| Condition | Effect | Where |
|---|---|---|
| A preset turns cover off: `set_no_cover_traffic`, the `no_cover` argument, the two-hop configuration, `no_cover_debug` in WASM | No cover packets. The client's link shows when it sends | `client-cover-traffic` |
| Service providers (network requester, IP packet router, nym-node service providers) default to `disable_poisson_rate: true` | No main-stream cover from them | `client-cover-traffic` |
| `set_no_per_hop_delays`, or the SOCKS5 `--medium-toggle` | Hop delays are zero. A mix forwards in arrival order with no delay | `mix-node-delay` |
| `disable_mix_hops`, or the two-hop configuration | No mixes on the route. No mix delay | `sphinx-packet-format`, `mix-node-delay` |
| A secondary packet size is set | Cover and real packets can differ in size distribution | `client-cover-traffic` |
| Backpressure, an invalid topology, or a full channel | The client sends less than the configured rate | `client-cover-traffic` |
| Acknowledgements | An acknowledgement is 386 bytes, not 2,413, so its size class shows that it is an acknowledgement | `sphinx-packet-format` |
| Gateways | Neither gateway delays. Only the three mixes hold a packet | `mix-node-delay` |
| The node trusts the header delay | A sender that wants no delay can set zero. A node does not enforce a minimum | `mix-node-delay` |
| Replay protection | Off when `unsafe_disabled` is set. The node forwards a replayed packet from an authorised network-monitor agent. The default false-positive rate is 1e-5. The node treats a tag as not seen when it holds a key but no filter for the rotation of that key | `sphinx-packet-format` |
| The replay filter is busy | A packet can wait up to 50 ms (`maximum_replay_detection_deferral`), or until 100 packets are pending, before its delay starts. 50 ms is more than three times the mean hop delay | `mix-node-delay` |
| `unsafe_disable_noise` on a node | Node-to-node links do not use Noise | Not a requirement. `nym-node/src/cli/helpers.rs`, `nym-node/src/node/mod.rs` |
| A SURB holds each hop's payload key seed | The party that holds the SURB can compute the reply payload as it looks after each hop | Not a requirement. Read from the `sphinx-packet` crate (`SURB::use_surb`) |
| Single use of a SURB | No code enforces it. `ReplySurb::apply_surb` consumes the value in one process, but a party can copy the bytes. A reused SURB gives the same replay tag at the first mix, so replay protection drops it, subject to the exceptions above. We read this last point from the code and did not test it | Not a requirement |

## Non-goals

The specs do not claim:

- that each Nym client sends cover traffic. Defaults turn it on. Named settings turn it off.
- a constant send rate, or any statistical property of the send times. No test checks the distribution.
- that cover and real packets are the same under every setting.
- that the MAC covers the payload, or that a node rejects an unknown Sphinx header version.
- that links between mixes are always encrypted. A node upgrades node-to-node TCP to Noise, but `unsafe_disable_noise` turns that off. We did not check the fallback to plain TCP.
- that a node enforces a minimum delay, or drops a packet whose delay is too large.
- that the hop count of a forward route is configurable. `surb_mix_hops` is in the configuration, but no code in `common/client-core` or `sdk` reads it.

## Findings for the code owners

1. **Replay protection, a key with no filter.** The node checks the filter of the rotation of the key that unwrapped the packet. A version 7 frame carries no rotation, so the node tries its primary key and then its secondary key. In `ReplayProtectionBloomfiltersInner::batch_check_and_set` (`nym-node/src/node/replay_protection/bloomfilter.rs`), the comment says that a tag with no matching filter is "most likely ... replayed ... so mark it as such". The code inserts `false` for each tag, which the handler reads as "not replayed". This case arises only when the node holds a key whose filter it does not hold. A replay from an older rotation fails earlier, at key resolution or at the MAC check.
2. **`use_legacy_sphinx_format`.** The client configuration has this field (default `true`), but no packet builder in this tree reads it.
3. **`surb_mix_hops`.** The configuration has this field, but no code in `common/client-core` or `sdk` reads it.
4. **The comment on the delay cap.** The comment near `DEFAULT_MAXIMUM_FORWARD_PACKET_DELAY` in `nym-node/src/config/mod.rs` gives a mean delay of 50 ms. The client default is 15 ms (`DEFAULT_AVERAGE_PACKET_DELAY`).
5. **Hop delays and the injected generator.** `generate_delays` in the `sphinx-packet` crate draws from `rand::rng()`, not from the generator that the preparer receives. `deterministic_route_selection` therefore fixes the route and not the delays. The owners can intend this behaviour. The spec records it.
