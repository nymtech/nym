# Design: Add Gateway TLS Penalties to the Config Score

The full design is [2026-12-07-gateway-pq-tls-design.md](../../../docs/design/web-pki-mlkem/2026-12-07-gateway-pq-tls-design.md), section "Phase 4". This file records the decisions for this change.

## Context

Operator distro mix (self-reported by 733 nodes): Ubuntu 24.04 460, Ubuntu 22.04 106, Ubuntu 26.04 90, Ubuntu 25.04 5, Debian 13 37, Debian 12 32, Debian 11 2, none reported 1. OpenSSL 3.5 or later (Ubuntu 26.04 and Debian 13) covers 127 nodes, 17.3%. IP certificates do not depend on the distro: a pinned lego release binary from upstream works on all of them.

So when the ML-KEM penalty rises above zero, about 82.5% of nodes that act as gateways get it until their operators upgrade the OS. No gateway gets the `ws://` penalty or the main penalty by necessity: every gateway can get an IP certificate. The ML-KEM penalty depends on the distro, because nginx and OpenSSL stay distro packages, and that is the reason it is a quarter of the main penalty.

## Decisions

- **Soft penalties, multiplied like `chain_interactions_penalty`.** A gateway without ML-KEM is degraded, not misconfigured, so it does not get a hard zero.
- **`Option<bool>` inputs.** `None` means "not a gateway" or "no probe result yet" and carries no penalty. A gateway is never left without a score because a probe has not run.
- **The calculator never contacts a node.** Probe results reach it through a cache, the same path as balance and feegrant, so the shared scoring logic stays a pure function.
- **The checks are about a valid certificate, not only a present one (decided 2026-12-08, D14).** For a gateway that announces a WSS port, the probe opens a validated `wss://` handshake to each announced address with the IP address as the certificate name and no SNI. The address passes only with a trusted chain, the IP address in the SAN and a certificate that has not expired. One failing address makes `uncovered_wss_address` true, and `uncovered_wss_penalty` applies. A hostname gateway without an IP certificate fails this check, because clients try `wss://<ip>` first.
- **An address that does not answer fails the check (decided 2026-12-08).** A refused or timed-out connection counts as no valid certificate. The first version gave no result for such an address, so that a prober without IPv6 penalised nobody. How many vantage points the orchestrator uses, and so how it avoids a false failure on IPv6, is part of the open question below.
- **A gateway without a WSS port takes the main penalty before phase 5** (decided 2026-12-08). From phase 5 it cannot be an entry gateway (`deprecate-gateway-plain-ws`).
- **The hostname certificate is checked when a hostname is announced, and recorded without a penalty.** It shows in the breakdown, so an operator sees a broken hostname certificate. The starting values put no penalty on it, because clients reach the gateway by IP address first.
- **The key type is recorded and a key below P-384 has a small penalty** (`weak_key_penalty`).
- **The ML-KEM probe offers only `X25519MLKEM768`, over TLS 1.3, without certificate validation** (changed on 2026-12-10; the first version validated certificates, so one certificate fault also cost the ML-KEM penalty). It uses the IP address path on each announced address, and the hostname path too when a hostname is announced. The certificate checks score the certificates. It must complete on the WSS port and on the node HTTPS site, 8443 then 443 (every node serves the HTTPS site on 8443 from 2026-12-08, D10; 443 stays for nodes that have not moved). A gateway with no TLS at all fails.
- **Starting values (decided 2026-12-08, N2).** Main penalty: warning only, then `0.10` after 4 weeks, then `0.25` after 8 weeks. The two smaller penalties (`no_mlkem_penalty`, `weak_key_penalty`) are a quarter of it: `0.025`, then `0.0625`. `plain_ws_penalty` stays at `0.0` until a later client release that the changelog names is in wide use. These are starting values in the deployment configuration, not in code, and the changelog announces each step before it applies. nym-api multiplies node performance by the config score (`nym-api/src/node_status_api/cache/refresher.rs:882` at `3564e289b8`), so the config score has full weight.
- **The orchestrator runs the checks and sends the results to nym-api (decided 2026-12-08, N3).** One place has the checks. In contract mode nym-api serves the config score that the orchestrator submits to the performance contract. For its own calculator nym-api receives the probe results as a signed batch next to the liveness and stress batches. nym-api's own monitor gets no TLS check.
- **No binary gate.** The checks apply to every node that announces the entry gateway role. The orchestrator sets `runs_nym_node_binary: true` for every node (`nym-network-monitor-v3/nym-network-monitor-orchestrator/src/aggregation/materialiser/config_score.rs:141-142`), and the calculator has no binary input (`common/nym-config-score/src/lib.rs:14-26`), so the delta removes the binary clause from the spec.
- **The orchestrator reports the coverage share (decided 2026-12-08, N1).** The share of all current entry gateways whose latest IP address certificate check passes on every announced IP address. A gateway without a result counts as not passing, and the gateways that a sweep did not probe count with their latest result (changed on 2026-12-10). Above 50%, NymVPN mixnet mode can rely on `wss://<ip>`. At 80% or more for 4 weeks in a row, phase 5 starts.
- **The probe builds its own rustls configuration.** It does not depend on `migrate-client-tls-aws-lc-rs`.
- **Bind address, not firewall.** `ws_localhost_only` sets `ws_bind_address` to `127.0.0.1:9000`. This works on hosts where the Network Tunnel Manager owns the firewall and UFW rules have no effect.
- **The listener stays public until a valid WSS certificate is served.** A gateway must never lose its only client path.
- **Zero by default in code, in the orchestrator and in nym-api.** With all four at zero every score equals its value before this change. The deployment sets the starting values.

## Network monitor liveness (resolved 2026-12-07)

The network-monitor-v3 agent used to open its gateway sessions over `ws://<announced-ip>:<clients_ws_port>` only, so that no operator proxy sat in the measurement path (`nym-network-monitor-v3/nym-network-monitor-agent/src/mixnet/client_session/mod.rs:50-59`). A gateway that binds `ws://` to localhost refuses that session. The owner resolved this on 2026-12-07: the agent connects over `wss://`, through nginx. It dials the assigned IP address itself, with no resolver, and runs TLS over that stream with the assigned IP address as the name, then with the gateway's hostname when the gateway has one and the first name fails, as a client does (changed on 2026-12-10; the first version used only the hostname for a gateway with one). Certificate validation is on. nginx sends the client address in `X-Real-IP`, and nym-node uses it as the connection's peer address only when the TCP peer is a loopback address. The agent gives up the "no operator proxy in the measurement path" property. The monitor exemption does not depend on the forwarded address, because the gateway grants it by the on-chain identity that the registration handshake proves (`gateway/src/node/client_handling/websocket/connection_handler/fresh.rs:476-491`).

Decisions that follow from it:

- **The agent dials the IP, then names the certificate.** The run still targets the one assigned address, so the per-address rotation keeps its meaning, and no resolver enters the measurement.
- **No fall back to `ws://` for a gateway that announces WSS.** A broken WSS path is a failed measurement, which is what a client sees.
- **The agent uses the unrestricted aws-lc-rs provider.** Liveness must not depend on a key-exchange policy. The ML-KEM probe measures that.
- **`X-Real-IP`, and only from a loopback peer.** nginx sets the header from `$remote_addr`, which replaces a value the client sent. A client on the public `ws://` port has a non-loopback TCP peer, so its header is ignored.
- **These two work items are in this change**, because the agent needs the hostname and WSS port the orchestrator starts to record here, and `ws_localhost_only` is the first setting that closes the old path.

- **Announced addresses match reachable addresses.** A gateway's announced addresses must match what clients and monitors can connect on (decided 2026-12-07). Changed on 2026-12-08: every announced address of a gateway that announces a WSS port must be covered by its certificate, and the phase 2 tooling fails otherwise. The tooling also refuses `ws_localhost_only` while an announced address is not covered, the monitor uses `wss://` at any announced address, and the coverage probe penalises an uncovered one. This settles the case of a gateway with an IPv4-only certificate and an announced IPv6 address. The check fails the run, and does not silently keep the listener public, because the operator's inventory states something untrue that only the operator can correct.

## Open questions

- **How often and from how many vantage points.** N3 decided that the orchestrator runs the probes. The interval and the number of vantage points are not decided. The plan wires one sweep into the orchestrator, off by default.
- **The dates of the penalty steps.** They follow from the release that ships the checks (4 and 8 weeks after it), which has no version yet.
