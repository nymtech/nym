# network-monitor-config-score Spec Delta

## MODIFIED Requirements

### Requirement: The config score is a version-freshness score, gated and penalised

The config score SHALL be `penalty ^ (versions_behind ^ penalty_scaling)`, where `versions_behind` is the weighted distance of the node's reported version from the on-chain version history. The score MUST be zero when the node does not run the `nym-node` binary, when the operator has not accepted the terms and conditions, or when the reported version is missing or does not parse as semver. When the node cannot transact on chain the score MUST be multiplied by `(1 - chain_interactions_penalty)`. For a node in a gateway role the score MUST additionally be multiplied by `(1 - plain_ws_penalty)` when its `offers_plain_ws` input is `Some(true)`, by `(1 - no_mlkem_penalty)` when its `negotiates_mlkem` input is `Some(false)`, and by `(1 - uncovered_wss_penalty)` when its `uncovered_wss_address` input is `Some(true)`. An input of `None` MUST leave the score unchanged. The three penalties MUST default to `0.0`, set through `ConfigScoreCalculator::with_gateway_tls_penalties`, and a calculator built without that call MUST score every node exactly as it did before these penalties existed.

This is nym-api's existing definition, relocated rather than revised. The gates are hard zeros because a node running the wrong binary or refusing the terms has misconfigured itself regardless of how fresh its version is, while the chain-interaction penalty is soft because an inability to transact degrades rather than disqualifies. The gateway penalties are soft for the same reason: a gateway that still accepts plain `ws://` from the public internet, that cannot negotiate ML-KEM key exchange, or whose certificate leaves out one of its announced addresses, still serves clients, through the client's fallback listener.

#### Scenario: A current, compliant, transacting node scores at the top
- **WHEN** a node runs `nym-node`, has accepted the terms, reports the latest version and holds at least the minimum balance
- **THEN** its config score is 1.0, since it is zero versions behind and takes no penalty

#### Scenario: An unaccepted terms and conditions zeroes the score
- **WHEN** a node has not accepted the operator terms and conditions
- **THEN** its config score is 0.0 regardless of its version or chain standing

#### Scenario: A non-nym-node binary zeroes the score
- **WHEN** a node's self-reported binary name is not `nym-node`
- **THEN** its config score is 0.0

#### Scenario: Missing or unparseable version information zeroes the score
- **WHEN** a node's reported version is missing or does not parse as semver
- **THEN** its config score is 0.0

#### Scenario: Being behind reduces the score
- **WHEN** a node reports a version several releases behind the on-chain head
- **THEN** its `versions_behind` is greater than zero and its config score is below 1.0

#### Scenario: Zero penalties reproduce the previous scores
- **WHEN** the three gateway penalties are `0.0` and a gateway has `offers_plain_ws = Some(true)`, `negotiates_mlkem = Some(false)` and `uncovered_wss_address = Some(true)`
- **THEN** its config score equals the score it had before the inputs existed

#### Scenario: A gateway that offers plain ws is penalised
- **WHEN** a current, compliant, transacting gateway has `offers_plain_ws = Some(true)`, `negotiates_mlkem = Some(true)`, and `plain_ws_penalty` is `p`
- **THEN** its config score is `1 - p`

#### Scenario: A gateway without ML-KEM is penalised
- **WHEN** a current, compliant, transacting gateway has `offers_plain_ws = Some(false)`, `negotiates_mlkem = Some(false)`, and `no_mlkem_penalty` is `q`
- **THEN** its config score is `1 - q`

#### Scenario: Both penalties multiply
- **WHEN** a current, compliant, transacting gateway has `offers_plain_ws = Some(true)` and `negotiates_mlkem = Some(false)`
- **THEN** its config score is `(1 - p) * (1 - q)`

#### Scenario: A gateway whose certificate leaves out an announced address is penalised
- **WHEN** a current, compliant, transacting gateway has `offers_plain_ws = Some(false)`, `negotiates_mlkem = Some(true)`, `uncovered_wss_address = Some(true)`, and `uncovered_wss_penalty` is `r`
- **THEN** its config score is `1 - r`

#### Scenario: A wss-only ML-KEM gateway takes neither penalty
- **WHEN** a gateway has `offers_plain_ws = Some(false)` and `negotiates_mlkem = Some(true)`
- **THEN** neither gateway penalty is applied

#### Scenario: A mixnode takes neither penalty
- **WHEN** a node is not in a gateway role
- **THEN** the three gateway inputs are `None` for it and no gateway penalty is applied, whatever the penalty values are

### Requirement: Config score has its own decomposed shape and storage

The orchestrator SHALL store config score in its own table keyed `(mixnet_epoch, node_id)`, holding the score together with when the epoch began and the subcomponents that produced it: versions behind, terms acceptance, whether it runs the `nym-node` binary, whether it has sufficient tokens, whether it is a feegrant grantee, and, for a gateway with a probe result, whether it offers plain `ws://` (`offers_plain_ws`), whether it negotiates ML-KEM (`negotiates_mlkem`) and whether an announced address fails the `wss://` handshake (`uncovered_wss_address`). The gateway factors MUST be nullable and MUST be null for a mixnode, for a gateway without a probe result, and on a row written before the columns existed. The served `ConfigScore` MUST carry them as optional fields that an older reader can ignore. It MUST NOT model config score as a probe test kind, nor force it into the score-and-count shape the probe aggregates share.

A node scores zero for several distinct reasons, and the decomposition is what lets a consumer tell a stale version from unaccepted terms from the wrong binary. That is why config score keeps its own shape rather than being collapsed to a bare number and a sample count.

#### Scenario: The decomposition distinguishes reasons for a zero
- **WHEN** a node scores zero because it has not accepted the terms
- **THEN** the stored row records the zero score and that terms were not accepted, distinguishable from a zero caused by a stale version

#### Scenario: Config score is not a probe test kind
- **WHEN** config score is stored for an epoch
- **THEN** it is not recorded as a stress or liveness aggregate, and the probe aggregate table's kind set is unchanged

#### Scenario: The gateway factors explain a reduced score
- **WHEN** a gateway's score is reduced because it offers plain `ws://`
- **THEN** the stored row records `offers_plain_ws` as true, distinguishable from a reduction caused by a stale version

#### Scenario: A row from before the columns reads as unknown
- **WHEN** a config score row written before the gateway columns existed is read
- **THEN** the gateway factors are absent, not false

## ADDED Requirements

### Requirement: Gateway TLS facts are probed and cached, never read at score time

The three gateway facts SHALL be established by probes and held in a cache (`node_gateway_tls_capability`) keyed by node, kept warm by a background sweep with its own interval, jitter and bounded concurrency, so that materialisation reads the cache and the scoring logic never contacts a node. The sweep MUST consider only described nodes that report the entry-gateway role, and MUST be off unless it is enabled explicitly.

The plain `ws://` probe SHALL attempt a WebSocket client handshake to `ws://<announced-ip>:<clients_ws_port>` on the gateway's announced addresses, and `offers_plain_ws` SHALL be true when any attempt completes the upgrade.

The ML-KEM probe SHALL open TLS 1.3 connections that offer only the `X25519MLKEM768` key-exchange group, with certificate validation on, to the gateway's WSS port and to its HTTPS port. It SHALL connect by hostname when the gateway announces one, and otherwise by one of the gateway's announced addresses. No node announces its HTTPS port, so the probe SHALL try 443 and then 8443. `negotiates_mlkem` SHALL be true only when both handshakes complete, and MUST be false when the gateway has no WSS port.

The coverage probe SHALL run for a gateway that announces a WSS port. It SHALL open a TLS connection, with the default key-exchange groups and certificate validation on, to `<ip>:<wss_port>` for every address the gateway announces, with that IP address as the name the certificate is validated against. `uncovered_wss_address` SHALL be true when the TCP connection to an announced address succeeds and the TLS handshake or the certificate validation for that address fails, because a client that picks that address gets no `wss://` connection, and the operator rule is a certificate for every announced address or for none. It SHALL be false when every reached address passes. An address that the prober cannot reach over TCP gives no result, so that a prober without IPv6 does not penalise an IPv6 address. `uncovered_wss_address` MUST be `None` for a gateway that announces no WSS port, and when the prober reached none of its addresses.

#### Scenario: An open public ws listener is detected
- **WHEN** a gateway accepts a WebSocket upgrade on its announced client port from the prober
- **THEN** its cached `offers_plain_ws` is true

#### Scenario: A localhost-only ws listener is detected as closed
- **WHEN** a gateway's client WebSocket listener is bound to `127.0.0.1`
- **THEN** its cached `offers_plain_ws` is false

#### Scenario: A gateway on OpenSSL 3.5 passes the ML-KEM probe
- **WHEN** a gateway serves a valid certificate and negotiates `X25519MLKEM768` on its WSS port and its HTTPS port
- **THEN** its cached `negotiates_mlkem` is true

#### Scenario: A gateway on OpenSSL 3.0 fails the ML-KEM probe
- **WHEN** a gateway on Ubuntu 24.04 serves a valid certificate and cannot negotiate `X25519MLKEM768`
- **THEN** its cached `negotiates_mlkem` is false

#### Scenario: A gateway with no TLS fails the ML-KEM probe without a connection
- **WHEN** a gateway announces no WSS port
- **THEN** its cached `negotiates_mlkem` is false, its cached `uncovered_wss_address` is absent, and no TLS connection is attempted

#### Scenario: Both common HTTPS ports are tried
- **WHEN** a gateway serves HTTPS on 8443
- **THEN** the probe tries 443, then 8443, and passes when the handshake on 8443 completes

#### Scenario: A certificate for every announced address passes the coverage probe
- **WHEN** a gateway announces `1.2.3.4`, `2001:db8::1` and a WSS port, and its certificate validates for both addresses
- **THEN** its cached `uncovered_wss_address` is false

#### Scenario: An IPv4-only certificate fails the coverage probe
- **WHEN** a gateway announces `1.2.3.4`, `2001:db8::1` and a WSS port, and the handshake to `[2001:db8::1]` fails certificate validation for that address
- **THEN** its cached `uncovered_wss_address` is true

#### Scenario: A hostname gateway without an IP certificate fails the coverage probe
- **WHEN** a gateway announces a hostname, a WSS port and `1.2.3.4`, and serves only its hostname certificate on `1.2.3.4`
- **THEN** its cached `uncovered_wss_address` is true, because a client tries `wss://1.2.3.4` first

#### Scenario: An unreachable address gives no coverage result
- **WHEN** the prober has no IPv6 route and a gateway announces `1.2.3.4` and `2001:db8::1`, and the certificate validates for `1.2.3.4`
- **THEN** its cached `uncovered_wss_address` is false

### Requirement: A gateway without a probe result is scored without gateway penalties

A described gateway whose on-chain standing is cached and whose TLS facts are not cached yet MUST be scored with the gateway inputs as `None`, and MUST NOT be left without a config score for that reason.

#### Scenario: A newly bonded gateway is scored
- **WHEN** an epoch begins and a gateway has a cached balance and no probe row
- **THEN** a config score is stored for it with no gateway penalty and with the gateway factors absent

### Requirement: The gateway penalties are configuration and default to zero in both systems

The orchestrator SHALL take the three penalties from `--plain-ws-penalty` (environment variable `NYM_NETWORK_MONITOR_PLAIN_WS_PENALTY`), `--no-mlkem-penalty` (environment variable `NYM_NETWORK_MONITOR_NO_MLKEM_PENALTY`) and `--uncovered-wss-penalty` (environment variable `NYM_NETWORK_MONITOR_UNCOVERED_WSS_PENALTY`). nym-api SHALL take them from `plain_ws_penalty`, `no_mlkem_penalty` and `uncovered_wss_penalty` in `PerformanceProviderDebug`. Each MUST default to `0.0` and MUST be rejected outside the range 0 to 1. nym-api SHALL expose `offers_plain_ws`, `negotiates_mlkem` and `uncovered_wss_address` as optional fields of `ConfigScoreV2`, absent when nym-api holds no probe result for the node.

A penalty MUST NOT be raised above zero in one system while the other system has no probe results for the same nodes, because the two scores would then differ for a reason other than the data each read.

#### Scenario: Default configuration changes no score
- **WHEN** the orchestrator and nym-api run with no penalty configured
- **THEN** every node's config score equals its score before this change

#### Scenario: An out-of-range penalty is rejected
- **WHEN** the orchestrator starts with `--plain-ws-penalty 1.5`
- **THEN** it refuses to start and names the value

#### Scenario: nym-api reports the factors when it has them
- **WHEN** nym-api holds a probe result for a gateway
- **THEN** that gateway's `ConfigScoreV2` carries `offers_plain_ws`, `negotiates_mlkem` and `uncovered_wss_address`
