# network-monitor-config-score Spec Delta

## MODIFIED Requirements

### Requirement: The config score is a version-freshness score, gated and penalised

The config score SHALL be `penalty ^ (versions_behind ^ penalty_scaling)`, where `versions_behind` is the weighted distance of the node's reported version from the on-chain version history. The score MUST be zero when the operator has not accepted the terms and conditions, or when the reported version is missing or does not parse as semver. When the node cannot transact on chain the score MUST be multiplied by `(1 - chain_interactions_penalty)`. For a node that announces the entry gateway role the score MUST additionally be multiplied by `(1 - uncovered_wss_penalty)` when its `uncovered_wss_address` input is `Some(true)`, by `(1 - no_mlkem_penalty)` when its `negotiates_mlkem` input is `Some(false)`, by `(1 - weak_key_penalty)` when its `weak_certificate_key` input is `Some(true)`, and by `(1 - plain_ws_penalty)` when its `offers_plain_ws` input is `Some(true)`. The `hostname_certificate_valid` input MUST NOT change the score. An input of `None` MUST leave the score unchanged. The four penalties MUST default to `0.0` in code, set through `ConfigScoreCalculator::with_gateway_tls_penalties`, and a calculator built without that call MUST score every node exactly as it did before these penalties existed.

This is nym-api's existing definition, relocated rather than revised, with one correction: the calculator has no binary input and the orchestrator records every bonded node as running `nym-node`, so the requirement no longer names a binary gate. The gates are hard zeros because a node refusing the terms has misconfigured itself regardless of how fresh its version is, while the chain-interaction penalty is soft because an inability to transact degrades rather than disqualifies. The gateway penalties are soft for the same reason: a gateway without a valid IP address certificate on an announced address, that cannot negotiate ML-KEM key exchange, that serves a key below P-384, or that still accepts plain `ws://` from the public internet, still serves some clients, through the next entry of the client's listener list.

#### Scenario: A current, compliant, transacting node scores at the top
- **WHEN** a node runs `nym-node`, has accepted the terms, reports the latest version and holds at least the minimum balance
- **THEN** its config score is 1.0, since it is zero versions behind and takes no penalty

#### Scenario: An unaccepted terms and conditions zeroes the score
- **WHEN** a node has not accepted the operator terms and conditions
- **THEN** its config score is 0.0 regardless of its version or chain standing

#### Scenario: Missing or unparseable version information zeroes the score
- **WHEN** a node's reported version is missing or does not parse as semver
- **THEN** its config score is 0.0

#### Scenario: Being behind reduces the score
- **WHEN** a node reports a version several releases behind the on-chain head
- **THEN** its `versions_behind` is greater than zero and its config score is below 1.0

#### Scenario: Zero penalties reproduce the previous scores
- **WHEN** the four gateway penalties are `0.0` and a gateway has `offers_plain_ws = Some(true)`, `negotiates_mlkem = Some(false)`, `uncovered_wss_address = Some(true)` and `weak_certificate_key = Some(true)`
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

#### Scenario: A gateway with a key below P-384 is penalised
- **WHEN** a current, compliant, transacting gateway has `uncovered_wss_address = Some(false)`, `negotiates_mlkem = Some(true)`, `weak_certificate_key = Some(true)`, `offers_plain_ws = Some(false)`, and `weak_key_penalty` is `k`
- **THEN** its config score is `1 - k`

#### Scenario: An invalid hostname certificate changes no score
- **WHEN** a current, compliant, transacting gateway passes every penalised check and has `hostname_certificate_valid = Some(false)`
- **THEN** its config score is 1.0 and the breakdown records `hostname_certificate_valid` as false

#### Scenario: A wss-only ML-KEM gateway with a valid IP address certificate takes no gateway penalty
- **WHEN** a gateway has `offers_plain_ws = Some(false)`, `negotiates_mlkem = Some(true)`, `uncovered_wss_address = Some(false)` and `weak_certificate_key = Some(false)`
- **THEN** no gateway penalty is applied

#### Scenario: A node without the entry gateway role takes no gateway penalty
- **WHEN** a node does not announce the entry gateway role
- **THEN** the gateway inputs are `None` for it and no gateway penalty is applied, whatever the penalty values are

### Requirement: Config score has its own decomposed shape and storage

The orchestrator SHALL store config score in its own table keyed `(mixnet_epoch, node_id)`, holding the score together with when the epoch began and the subcomponents that produced it: versions behind, terms acceptance, whether it runs the `nym-node` binary (kept for wire compatibility; every bonded node is recorded as running it), whether it has sufficient tokens, whether it is a feegrant grantee, and, for a gateway with a probe result, whether an announced IP address lacks a valid IP address certificate (`uncovered_wss_address`), whether it negotiates ML-KEM (`negotiates_mlkem`), whether a served certificate key is below P-384 (`weak_certificate_key`), whether its hostname certificate is valid (`hostname_certificate_valid`) and whether it offers plain `ws://` (`offers_plain_ws`). The gateway factors MUST be nullable and MUST be null for a mixnode, for a gateway without a probe result, and on a row written before the columns existed. The served `ConfigScore` MUST carry them as optional fields that an older reader can ignore. In contract mode, where nym-api serves the score that the orchestrator submitted to the performance contract for a committed epoch, the score SHALL stay the contract value and these breakdown fields SHALL stay absent. nym-api SHALL show the latest probe result it holds for the node, with the time of that result, in a separate field of the node annotation, so that a consumer does not read a probe newer than the epoch as the cause of the score (added on 2026-12-14). It MUST NOT model config score as a probe test kind, nor force it into the score-and-count shape the probe aggregates share.

A node scores zero for several distinct reasons, and the decomposition is what lets a consumer tell a stale version from unaccepted terms. That is why config score keeps its own shape rather than being collapsed to a bare number and a sample count.

#### Scenario: The decomposition distinguishes reasons for a zero
- **WHEN** a node scores zero because it has not accepted the terms
- **THEN** the stored row records the zero score and that terms were not accepted, distinguishable from a zero caused by a stale version

#### Scenario: Config score is not a probe test kind
- **WHEN** config score is stored for an epoch
- **THEN** it is not recorded as a stress or liveness aggregate, and the probe aggregate table's kind set is unchanged

#### Scenario: The gateway factors explain a reduced score
- **WHEN** a gateway's score is reduced because it offers plain `ws://`
- **THEN** the stored row records `offers_plain_ws` as true, distinguishable from a reduction caused by a stale version

#### Scenario: Contract mode shows the probe values
- **WHEN** nym-api serves a gateway's config score in contract mode and holds a fresh probe result for that gateway in which `negotiates_mlkem` is false
- **THEN** the annotation has the contract score, no gateway factors in the breakdown, and a latest probe result with `negotiates_mlkem` false and its time; a gateway without a fresh result has no latest probe result

#### Scenario: A row from before the columns reads as unknown
- **WHEN** a config score row written before the gateway columns existed is read
- **THEN** the gateway factors are absent, not false

## ADDED Requirements

### Requirement: Gateway TLS facts are probed and cached, never read at score time

The network-monitor-v3 orchestrator SHALL establish the gateway TLS facts by probes and hold them in a cache (`node_gateway_tls_capability`) keyed by node, kept warm by a background sweep with its own interval, jitter and bounded concurrency, so that materialisation reads the cache and the scoring logic never contacts a node. The sweep MUST consider every described node that reports the entry-gateway role, with no condition on the binary it runs, and MUST be off unless it is enabled explicitly. The jitter MUST NOT exceed half the interval, and the orchestrator MUST refuse to start otherwise. nym-api's own network monitor MUST NOT run these checks.

The IP address certificate check SHALL run on each announced IP address of the gateway. It SHALL open a TLS connection, with the default key-exchange groups and certificate validation on, to `<ip>:<wss_port>`, with that IP address as the name the certificate is validated against and no SNI. An address passes only when the certificate chain is trusted, the IP address is in the certificate's subject alternative names, and the certificate has not expired. `uncovered_wss_address` SHALL be true when one announced address does not pass: a failed handshake, a failed validation, an expired certificate, a refused connection or a timeout. An address that does not answer counts as no valid certificate. `uncovered_wss_address` SHALL be true for a gateway that announces no WSS port, and false when every announced address passes. A present certificate that is not valid MUST NOT pass.

When the gateway announces a hostname, the hostname certificate check SHALL open a TLS connection to `<ip>:<wss_port>` on each announced address with the hostname as SNI and as the name the certificate is validated against. `hostname_certificate_valid` SHALL be true when each passes and false when one fails, and MUST be `None` without a hostname.

The key type check SHALL record the key type of each certificate a completed handshake returns. `weak_certificate_key` SHALL be true when one key is below P-384 (P-256, or any RSA key), false otherwise, and `None` when no handshake completed.

The ML-KEM probe SHALL open TLS 1.3 connections that offer only the `X25519MLKEM768` key-exchange group, with certificate validation off, to the gateway's WSS port and to the node HTTPS site, on each announced address, and with the hostname as well when a hostname is announced. It measures the key exchange only: an invalid hostname certificate or a missing IP address certificate MUST NOT make `negotiates_mlkem` false, because the hostname result has no penalty and `uncovered_wss_address` already scores the IP address certificate. A connection that is refused or times out SHALL be left out, because no handshake took place. For the WSS port `uncovered_wss_address` already counts such an address. For the node HTTPS site this is on purpose: HTTPS reachability is not a score input, and a port closed at the provider is not missing ML-KEM. Every node serves the node HTTPS site on 8443, and nodes that have not moved yet serve it on 443, so the probe SHALL try 8443 and then 443. `negotiates_mlkem` SHALL be true only when at least one handshake completes and every handshake on an accepted connection completes, and MUST be false when the gateway has no WSS port.

The plain `ws://` probe SHALL attempt a WebSocket client handshake to `ws://<announced-ip>:<clients_ws_port>` on the gateway's announced addresses, and `offers_plain_ws` SHALL be true when any attempt completes the upgrade.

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

#### Scenario: A gateway without a WSS port fails the checks without a connection
- **WHEN** a gateway announces no WSS port
- **THEN** its cached `negotiates_mlkem` is false, its cached `uncovered_wss_address` is true, and no TLS connection is attempted

#### Scenario: Both HTTPS ports are tried, 8443 first
- **WHEN** a node that has not moved yet serves HTTPS on 443 only
- **THEN** the probe tries 8443, then 443, and passes when the handshake on 443 completes

#### Scenario: A certificate for every announced address passes the coverage probe
- **WHEN** a gateway announces `1.2.3.4`, `2001:db8::1` and a WSS port, and its certificate validates for both addresses
- **THEN** its cached `uncovered_wss_address` is false

#### Scenario: An IPv4-only certificate fails the coverage probe
- **WHEN** a gateway announces `1.2.3.4`, `2001:db8::1` and a WSS port, and the handshake to `[2001:db8::1]` fails certificate validation for that address
- **THEN** its cached `uncovered_wss_address` is true

#### Scenario: A hostname gateway without an IP certificate fails the coverage probe
- **WHEN** a gateway announces a hostname, a WSS port and `1.2.3.4`, and serves only its hostname certificate on `1.2.3.4`
- **THEN** its cached `uncovered_wss_address` is true, because a client tries `wss://1.2.3.4` first

#### Scenario: An address that does not answer fails the check
- **WHEN** a gateway announces `1.2.3.4` and `2001:db8::1`, the certificate validates for `1.2.3.4`, and `2001:db8::1` refuses the connection or does not answer
- **THEN** its cached `uncovered_wss_address` is true

#### Scenario: An expired certificate fails the check
- **WHEN** a gateway serves an IP address certificate for each announced address, and one of them has expired
- **THEN** its cached `uncovered_wss_address` is true

#### Scenario: A certificate with a P-256 key is recorded as weak
- **WHEN** a gateway serves a valid IP address certificate with a P-256 key on each announced address
- **THEN** its cached `uncovered_wss_address` is false and its cached `weak_certificate_key` is true

#### Scenario: An invalid hostname certificate is recorded while the IP address certificate is valid
- **WHEN** a gateway announces a hostname, serves a valid IP address certificate without SNI, and serves a certificate that does not validate for the hostname when the hostname is sent as SNI
- **THEN** its cached `uncovered_wss_address` is false and its cached `hostname_certificate_valid` is false

#### Scenario: A certificate fault does not fail the ML-KEM probe
- **WHEN** a gateway on OpenSSL 3.5 announces a hostname and a WSS port, has no IP address certificate, and negotiates `X25519MLKEM768` on every handshake
- **THEN** its cached `uncovered_wss_address` is true and its cached `negotiates_mlkem` is true

### Requirement: The orchestrator reports the IP address certificate coverage of entry gateways

After each sweep the orchestrator SHALL record the number of all current entry gateways and the number whose latest cached result passed the IP address certificate check on every announced IP address, and SHALL count as not passing a current entry gateway that has no cached result, or whose cached result is older than twice the sweep interval. A sweep probes only the gateways that are due, so the counts MUST come from the cached results of all entry gateways and not from the gateways of that sweep. The orchestrator SHALL serve the latest share and the history of the last 28 days on its HTTP API and the latest share as a Prometheus gauge. This share is the measure of the transition: above 50% NymVPN mixnet mode can rely on `wss://<ip>`, and at 80% or more for 4 weeks in a row the removal of plain `ws://` starts (`deprecate-gateway-plain-ws`).

#### Scenario: The coverage share is recorded after a sweep
- **WHEN** there are three entry gateways, a sweep probes one of them because only that one is due, and the cached results of two of the three pass the IP address certificate check on every announced IP address
- **THEN** the orchestrator records a coverage row with three gateways and two passing, and serves a share of two thirds

#### Scenario: A gateway without a result counts as not passing
- **WHEN** there are four entry gateways, two have a passing cached result, one has a failing result and one has no result yet
- **THEN** the orchestrator records a coverage row with four gateways and two passing

#### Scenario: An old result does not count as passing
- **WHEN** there are two entry gateways with passing cached results, one probed less than twice the interval ago and one probed earlier
- **THEN** the orchestrator records a coverage row with two gateways and one passing

### Requirement: A gateway without a probe result is scored without gateway penalties

A described gateway whose on-chain standing is cached and whose TLS facts are not cached yet MUST be scored with the gateway inputs as `None`, and MUST NOT be left without a config score for that reason.

#### Scenario: A newly bonded gateway is scored
- **WHEN** an epoch begins and a gateway has a cached balance and no probe row
- **THEN** a config score is stored for it with no gateway penalty and with the gateway factors absent

### Requirement: The gateway penalties are configuration and default to zero in both systems

The orchestrator SHALL take the four penalties from `--uncovered-wss-penalty` (environment variable `NYM_NETWORK_MONITOR_UNCOVERED_WSS_PENALTY`), `--no-mlkem-penalty` (environment variable `NYM_NETWORK_MONITOR_NO_MLKEM_PENALTY`), `--weak-key-penalty` (environment variable `NYM_NETWORK_MONITOR_WEAK_KEY_PENALTY`) and `--plain-ws-penalty` (environment variable `NYM_NETWORK_MONITOR_PLAIN_WS_PENALTY`). nym-api SHALL take them from `uncovered_wss_penalty`, `no_mlkem_penalty`, `weak_key_penalty` and `plain_ws_penalty` in `PerformanceProviderDebug`. Each MUST default to `0.0` in code and MUST be rejected outside the range 0 to 1. nym-api SHALL expose `uncovered_wss_address`, `negotiates_mlkem`, `weak_certificate_key`, `hostname_certificate_valid` and `offers_plain_ws` as optional fields of `ConfigScoreV2`, absent when nym-api holds no probe result for the node.

The orchestrator SHALL send its probe results to nym-api as a signed batch from an authorised monitor, and nym-api SHALL use the latest result of each node as the gateway inputs of its own config score. A penalty MUST NOT be raised above zero in one system while the other system has no probe results for the same nodes, because the two scores would then differ for a reason other than the data each read.

The deployment SHALL use these starting values, and the operator changelog SHALL announce each step before it applies: `uncovered_wss_penalty` `0.0` (warning only) when the checks ship, `0.10` four weeks later, `0.25` eight weeks later; `no_mlkem_penalty` and `weak_key_penalty` a quarter of that at each step (`0.0`, `0.025`, `0.0625`); `plain_ws_penalty` `0.0` until a later client release that the changelog names is in wide use.

#### Scenario: Default configuration changes no score
- **WHEN** the orchestrator and nym-api run with no penalty configured
- **THEN** every node's config score equals its score before this change

#### Scenario: An out-of-range penalty is rejected
- **WHEN** the orchestrator starts with `--plain-ws-penalty 1.5`
- **THEN** it refuses to start and names the value

#### Scenario: nym-api reports the factors when it has them
- **WHEN** nym-api holds a probe result for a gateway that the orchestrator sent
- **THEN** that gateway's `ConfigScoreV2` carries `uncovered_wss_address`, `negotiates_mlkem`, `weak_certificate_key`, `hostname_certificate_valid` and `offers_plain_ws`

#### Scenario: A batch from a signer that is not an authorised monitor is rejected
- **WHEN** nym-api receives a gateway TLS batch signed by a key outside the authorised monitor set
- **THEN** it stores nothing from that batch
