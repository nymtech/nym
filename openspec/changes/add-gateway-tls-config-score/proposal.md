# Add Gateway TLS Penalties to the Config Score

## Why

After `add-gateway-pq-tls` and `add-gateway-ip-certificates`, a gateway operator can serve ML-KEM key exchange and can stop serving plain `ws://`, but nothing rewards doing so, and nothing catches a certificate that leaves out an announced address. The approved design ([design](../../../docs/design/web-pki-mlkem/2026-12-07-gateway-pq-tls-design.md), phase 4) adds soft penalties for gateways to the config score, computed the way the chain-interaction penalty is, and gives operators a setting that binds `ws://` to localhost.

## What Changes

- The network monitor config score checks the TLS configuration of each entry gateway (decided 2026-12-08, D14): a valid, unexpired IP address certificate on each announced IP address (trusted chain, the IP address in the SAN, not expired); the hostname certificate when a hostname is announced; the key type of each served certificate; and `X25519MLKEM768` offered. An announced address that does not answer counts as no valid certificate. A gateway that announces no WSS port fails the check before phase 5.
- `NodeConfigInputs` gains `offers_plain_ws`, `negotiates_mlkem`, `uncovered_wss_address`, `weak_certificate_key` and `hostname_certificate_valid`, all `Option<bool>`. `ConfigScoreCalculator::with_gateway_tls_penalties(plain_ws_penalty, no_mlkem_penalty, uncovered_wss_penalty, weak_key_penalty)` sets four multiplicative penalties, all `0.0` in code. `hostname_certificate_valid` is recorded and carries no penalty.
- Starting values (decided 2026-12-08, N2): the main penalty (`uncovered_wss_penalty`) is a warning only when the check ships, `0.10` four weeks later and `0.25` eight weeks later. `no_mlkem_penalty` and `weak_key_penalty` are a quarter of it: `0.025`, then `0.0625`. `plain_ws_penalty` stays and is `0.0` until a later client release that the changelog names is in wide use. The changelog announces each step before it applies.
- The network-monitor-v3 orchestrator runs the checks (decided 2026-12-08, N3), caches the results in a new table `node_gateway_tls_capability`, stores the factors with each epoch's config score, and sends the results to nym-api as a signed batch. nym-api's own monitor gets no TLS check. The checks apply to every node that announces the entry gateway role, with no binary gate.
- The orchestrator records the coverage share after each sweep: the share of entry gateways where the IP address certificate check passes on every announced IP address (decided 2026-12-08, N1). It serves the share on its HTTP API and as a Prometheus gauge. Above 50%, NymVPN mixnet mode can rely on `wss://<ip>`. At 80% or more for 4 weeks in a row, `deprecate-gateway-plain-ws` starts.
- The orchestrator's description of a gateway now records the announced hostname and WSS port, which the probes read with the announced addresses. Nodes announce no covered-address list and no HTTPS port (changed on 2026-12-08). Every node serves the node HTTPS site on 8443 (decided 2026-12-08, D10), so the probes try HTTPS on 8443, then 443 for nodes that have not moved yet.
- The orchestrator gains `--plain-ws-penalty`, `--no-mlkem-penalty`, `--uncovered-wss-penalty` and `--weak-key-penalty`. nym-api gains `plain_ws_penalty`, `no_mlkem_penalty`, `uncovered_wss_penalty` and `weak_key_penalty` in `PerformanceProviderDebug`, and the five factors in `ConfigScoreV2`.
- The ansible nym role gains `ws_localhost_only` (default `false`), which binds nym-node's client WebSocket listener to `127.0.0.1:9000` once nginx serves a valid WSS certificate. `nym-node-install.sh` reads `WS_LOCALHOST_ONLY` and `nym-node-cli.py` gains `--ws-localhost-only`. The nginx WSS proxy points at `127.0.0.1:9000`.
- The network-monitor-v3 agent opens its gateway session over `wss://` when the gateway announces WSS. The assignment gains `GatewayProbeTarget::wss`.
- nym-node takes the client address of a WebSocket connection from `X-Real-IP` when the TCP peer is a loopback address. The nginx WSS vhost gains `proxy_set_header X-Real-IP $remote_addr;`.
- The role, `setup-nginx-proxy-wss.sh` and `nym-node-cli.py` refuse to bind `ws://` to localhost while the gateway announces an address that its IP certificate does not cover.
- The operator docs gain an upgrade guide with "Manual steps" and "Ansible" tabs.

This change sets the starting penalty values and the component that runs the probes. How often the orchestrator runs the probes, and from how many vantage points, is not decided yet.

## Non-goals

- Transport TLS only. This change covers the TLS connection between a client and nginx on a gateway. Elliptic-curve cryptography in ed25519 identity keys, in Sphinx packet headers, in the client-gateway shared-key handshake and in Nyx signatures is out of scope.
- No custom nginx or OpenSSL build. Gateways use the distro packages.
- No ML-DSA or other post-quantum signatures or certificates.
- No change to the nym-bridge TLS listener on 443 or to the QUIC transport.
- No new on-chain bond fields.
- No penalty value above zero on the day the checks ship: the first step comes four weeks later, after the changelog announces it.
- No penalty for mixnodes.
- No binary gate: the delta removes the binary clause of the existing requirement, because the calculator has no binary input and the orchestrator sets `runs_nym_node_binary: true` for every node.
- No change of the default exposure of `ws://`. `deprecate-gateway-plain-ws` changes the default.

## Network monitor liveness (resolved)

The network-monitor-v3 agent used to open its gateway sessions over `ws://<announced-ip>:<clients_ws_port>` only, so that no operator proxy sat in the measurement path (`nym-network-monitor-v3/nym-network-monitor-agent/src/mixnet/client_session/mod.rs:50-59`). A gateway that binds `ws://` to localhost refuses that session. The owner resolved this on 2026-12-07: the agent connects over `wss://`, through nginx. It dials the assigned IP address itself, with no resolver, and runs TLS over that stream with the assigned IP address as the name, then with the gateway's hostname when the gateway has one and the first name fails, as a client does (changed on 2026-12-10). Certificate validation is on. nginx sends the client address in `X-Real-IP`, and nym-node uses it as the connection's peer address only when the TCP peer is a loopback address. The agent gives up the "no operator proxy in the measurement path" property. The monitor exemption does not depend on the forwarded address, because the gateway grants it by the on-chain identity that the registration handshake proves (`gateway/src/node/client_handling/websocket/connection_handler/fresh.rs:476-491`).

The `ws_localhost_only` setting MUST NOT be released before the agent change and the nym-node change are live.

A gateway's announced addresses must match what clients and monitors can connect on (decided 2026-12-07). Changed on 2026-12-08: a gateway that announces a WSS port must have a certificate for every announced address. The phase 2 tooling fails when the certificate covers only some of them, the tooling also refuses `ws_localhost_only` in that case, and the coverage probe penalises a gateway whose announced address fails a validated `wss://` handshake. The monitor uses `wss://` at any announced address of a gateway that announces a WSS port. This settles the case of a gateway with an IPv4-only certificate and an announced IPv6 address.

## Capabilities

### New Capabilities

- `gateway-plain-ws-listener`: how an operator controls whether a gateway's plain client WebSocket listener is reachable from the public internet.

### Modified Capabilities

- `network-monitor-config-score`: four gateway penalties, their inputs, the TLS checks and cache that supply them, the five new stored factors, the coverage share, and the removal of the binary clause.
- `nym-network-monitor`: the node refresher records the gateway's hostname and WSS port, the orchestrator schema gains the probe cache, and gateway client sessions move from plain `ws://` to `wss://` where the gateway announces it.

## Impact

- Code: `common/nym-config-score`, `nym-network-monitor-v3/nym-network-monitor-orchestrator` (migration `07_gateway_tls_capability.sql`, prober, refresher, materialiser, CLI), `nym-network-monitor-orchestrator-requests`, `nym-network-monitor-agent` (`client_session`, `tested_node.rs`), `gateway/src/node/client_handling/websocket` (`listener.rs`, `connection_handler/fresh.rs`), `nym-api` and `nym-api-requests`, `ansible/nym-node/roles/nym`, `ansible/nym-node/roles/nginx`, `scripts/nym-node-setup`.
- APIs: five optional fields on the orchestrator's `ConfigScore` and on nym-api's `ConfigScoreV2`, one optional field on the agent assignment's `GatewayProbeTarget`, a new signed batch submission from the orchestrator to nym-api, and the coverage share route on the orchestrator. Old readers ignore the new fields.
- Not as the design states: nym-api's `/config-score-details` returns the contract's scoring parameters, not per-node factors (`nym-api/src/node_status_api/handlers/mod.rs:54`), so the factors go into `ConfigScoreV2`. nym-api has no probe results of its own: the orchestrator sends them. In contract mode nym-api serves the config score that the orchestrator submits to the performance contract, so the penalties reach it with no other change.
- Operators: no score change while the penalties are a warning only. Then a gateway without a valid IP address certificate on every announced IP address loses 10% of its config score, and later 25%; the config score multiplies the node performance value in nym-api (`nym-api/src/node_status_api/cache/refresher.rs:882` on `develop`). An operator who sets `ws_localhost_only` cuts off old clients that reach the gateway over `ws://`.
- Plan: [phase-4-config-score.md](../../../docs/design/web-pki-mlkem/plans/phase-4-config-score.md).
