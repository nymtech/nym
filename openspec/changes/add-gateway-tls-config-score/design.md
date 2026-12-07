# Design: Add Gateway TLS Penalties to the Config Score

The full design is [2026-12-07-gateway-pq-tls-design.md](../../../docs/design/web-pki-mlkem/2026-12-07-gateway-pq-tls-design.md), section "Phase 4". This file records the decisions for this change.

## Context

Operator distro mix (self-reported by 733 nodes): Ubuntu 24.04 460, Ubuntu 22.04 106, Ubuntu 26.04 90, Ubuntu 25.04 5, Debian 13 37, Debian 12 32, Debian 11 2, none reported 1. OpenSSL 3.5 or later (Ubuntu 26.04 and Debian 13) covers 127 nodes, 17.3%. IP certificates do not depend on the distro: a pinned lego release binary from upstream works on all of them.

So when the ML-KEM penalty rises above zero, about 82.5% of nodes that act as gateways get it until their operators upgrade the OS. No gateway gets the `ws://` penalty by necessity: every hostless gateway can get an IP certificate. The ML-KEM penalty depends on the distro, because nginx and OpenSSL stay distro packages, and that is the reason it starts at zero and rises in announced steps.

## Decisions

- **Soft penalties, multiplied like `chain_interactions_penalty`.** A gateway without ML-KEM is degraded, not misconfigured, so it does not get a hard zero.
- **`Option<bool>` inputs.** `None` means "not a gateway" or "no probe result yet" and carries no penalty. A gateway is never left without a score because a probe has not run.
- **The calculator never contacts a node.** Probe results reach it through a cache, the same path as balance and feegrant, so the shared scoring logic stays a pure function.
- **The ML-KEM probe offers only `X25519MLKEM768`, over TLS 1.3, with certificate validation.** It connects by hostname when the gateway has one, otherwise by an announced IP address. It must complete on the WSS port and on the HTTPS port, 443 then 8443, because no node announces its HTTPS port (changed on 2026-12-08). A gateway with no TLS at all fails.
- **A coverage probe checks every announced address.** Added on 2026-12-08, when the covered-address field was removed. For a gateway that announces a WSS port, the probe opens a validated `wss://` handshake to each announced address with the IP address as the certificate name. An address that the prober reaches over TCP and that fails the handshake makes `uncovered_wss_address` true, and `uncovered_wss_penalty` applies. An address the prober cannot reach gives no result, so a prober without IPv6 penalises nobody. A hostname gateway without an IP certificate fails this probe too, because clients try `wss://<ip>` first.
- **The probe builds its own rustls configuration.** It does not depend on `migrate-client-tls-aws-lc-rs`.
- **Bind address, not firewall.** `ws_localhost_only` sets `ws_bind_address` to `127.0.0.1:9000`. This works on hosts where the Network Tunnel Manager owns the firewall and UFW rules have no effect.
- **The listener stays public until a valid WSS certificate is served.** A gateway must never lose its only client path.
- **Zero by default, in the orchestrator and in nym-api.** With all three at zero every score equals its value before this change.

## Network monitor liveness (resolved 2026-12-07)

The network-monitor-v3 agent used to open its gateway sessions over `ws://<announced-ip>:<clients_ws_port>` only, so that no operator proxy sat in the measurement path (`nym-network-monitor-v3/nym-network-monitor-agent/src/mixnet/client_session/mod.rs:50-59`). A gateway that binds `ws://` to localhost refuses that session. The owner resolved this on 2026-12-07: the agent connects over `wss://`, through nginx. It dials the assigned IP address itself, with no resolver, and runs TLS over that stream with the gateway's hostname as the name, or the assigned IP address for a gateway without a hostname. Certificate validation is on. nginx sends the client address in `X-Real-IP`, and nym-node uses it as the connection's peer address only when the TCP peer is a loopback address. The agent gives up the "no operator proxy in the measurement path" property. The monitor exemption does not depend on the forwarded address, because the gateway grants it by the on-chain identity that the registration handshake proves (`gateway/src/node/client_handling/websocket/connection_handler/fresh.rs:476-491`).

Decisions that follow from it:

- **The agent dials the IP, then names the certificate.** The run still targets the one assigned address, so the per-address rotation keeps its meaning, and no resolver enters the measurement.
- **No fall back to `ws://` for a gateway that announces WSS.** A broken WSS path is a failed measurement, which is what a client sees.
- **The agent uses the unrestricted aws-lc-rs provider.** Liveness must not depend on a key-exchange policy. The ML-KEM probe measures that.
- **`X-Real-IP`, and only from a loopback peer.** nginx sets the header from `$remote_addr`, which replaces a value the client sent. A client on the public `ws://` port has a non-loopback TCP peer, so its header is ignored.
- **These two work items are in this change**, because the agent needs the hostname and WSS port the orchestrator starts to record here, and `ws_localhost_only` is the first setting that closes the old path.

- **Announced addresses match reachable addresses.** A gateway's announced addresses must match what clients and monitors can connect on (decided 2026-12-07). Changed on 2026-12-08: every announced address of a gateway that announces a WSS port must be covered by its certificate, and the phase 2 tooling fails otherwise. The tooling also refuses `ws_localhost_only` while an announced address is not covered, the monitor uses `wss://` at any announced address, and the coverage probe penalises an uncovered one. This settles the case of a gateway with an IPv4-only certificate and an announced IPv6 address. The check fails the run, and does not silently keep the listener public, because the operator's inventory states something untrue that only the operator can correct.

## Open questions

- **Who runs the probes.** The design leaves open which monitor component runs them, how often, and from how many vantage points. The plan wires one sweep into the orchestrator, off by default.
- **Where nym-api gets probe results.** It has none today.
- **Penalty values and dates.** Supplied during building.
