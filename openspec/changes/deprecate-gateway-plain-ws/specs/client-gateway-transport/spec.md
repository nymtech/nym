# client-gateway-transport Spec Delta

## MODIFIED Requirements

### Requirement: A gateway has two listeners, tried in order

The client SHALL hold a gateway's listeners as `GatewayListeners { primary, fallback }`, built from `RoutingNode::ws_entry_address_with_fallback(prefer_ipv6, no_hostname)`, or from `RoutingNode::wss_entry_address_with_fallback(prefer_ipv6, no_hostname)` when the client sets `must_use_tls`. When the gateway announces a WSS port, `primary` SHALL be `wss://<announced ip>:<wss_port>`, and `fallback` SHALL be `wss://<hostname>:<wss_port>` when the gateway has a hostname and the client does not set `no_hostname`, otherwise `ws://<announced ip>:<ws_port>`, or no `fallback` when the client sets `must_use_tls`. When the gateway announces no WSS port, `primary` and `fallback` SHALL be the addresses the client used before phase 2. When connecting, the client SHALL try `primary`, then `fallback`.

The client SHALL move to `fallback` only when it cannot open a TCP connection to `primary`: a DNS failure, no address, a refused connection, an unreachable host or a timeout. A failure after the TCP connection is open (a TLS failure, a certificate validation failure, or a failed WebSocket upgrade) MUST end the attempt for that gateway with that error, and the client MUST NOT try `fallback`. This rule holds for both kinds of `fallback`, `wss://<hostname>` and `ws://<ip>`. Every announced address of a gateway that announces a WSS port must be covered by its certificate, so a gateway with a hostname and no IP certificate is not reachable through `fallback` under this rule.

When plain `ws://` is not allowed (see "Plain ws is off by default"), the client MUST skip every listener with scheme `ws`.

#### Scenario: A WSS port and a hostname
- **WHEN** a gateway has hostname `gateway.example`, announced address `1.2.3.4` and WSS port 9001
- **THEN** `primary` is `wss://1.2.3.4:9001` and `fallback` is `wss://gateway.example:9001`

#### Scenario: A WSS port and no hostname
- **WHEN** a gateway has announced address `1.2.3.4`, WSS port 9001 and no hostname
- **THEN** `primary` is `wss://1.2.3.4:9001` and `fallback` is `ws://1.2.3.4:9000`

#### Scenario: A refused TCP connection moves to the fallback
- **WHEN** the TCP connection to `primary` is refused and `fallback` accepts
- **THEN** the client connects through `fallback`

#### Scenario: An untrusted certificate does not fall back
- **WHEN** `primary` accepts the TCP connection and presents a certificate the client does not trust
- **THEN** the attempt fails with an error that names the certificate, and no connection is made to `fallback`, whether it is `wss://<hostname>` or `ws://<ip>`

#### Scenario: Bytes that are not TLS do not fall back
- **WHEN** `primary` accepts the TCP connection and answers with bytes that are not a TLS handshake
- **THEN** the attempt fails and no connection is made to any other listener

## ADDED Requirements

### Requirement: Every plain ws connection logs a deprecation warning

Before each connection attempt to a listener with scheme `ws`, the client SHALL log a warning that names the address, states that the connection has no TLS and that `ws://` is deprecated, and tells the user to choose a gateway that announces `wss://`. It MUST NOT log this warning for a `wss://` listener.

#### Scenario: A fallback to ws is logged
- **WHEN** a client falls back to `ws://1.2.3.4:9000`
- **THEN** a warning that contains that address and the word "deprecated" is logged

#### Scenario: A wss connection is not logged as deprecated
- **WHEN** a client connects to `wss://1.2.3.4:9001`
- **THEN** no deprecation warning is logged

### Requirement: Gateway selection prefers gateways that announce WSS

When the client chooses a gateway itself, by latency or at random, and at least one candidate gateway has a `wss://` candidate address, the client SHALL choose only among those gateways. When no candidate has one and plain `ws://` is allowed, it SHALL choose among all candidates. When the caller requires TLS and no candidate has one, selection MUST fail with the existing "no WSS gateways" error. A gateway that the user names MUST NOT be filtered out by this preference.

#### Scenario: WSS gateways are preferred
- **WHEN** the candidates are two gateways that announce WSS and one that does not
- **THEN** the chosen gateway is one of the two that announce WSS

#### Scenario: A network without WSS still works
- **WHEN** no candidate announces WSS and plain `ws://` is allowed
- **THEN** selection returns one of the candidates

#### Scenario: A named gateway is used as named
- **WHEN** the user names a gateway that announces no WSS, and plain `ws://` is allowed
- **THEN** the client uses that gateway

### Requirement: Plain ws is off by default

From the release that carries the supplied date, `DEFAULT_ALLOW_PLAIN_WS` SHALL be `false`, and a client SHALL NOT connect to a gateway over `ws://` unless the configuration field `allow_plain_ws` is set to true. With `allow_plain_ws` false, selection SHALL behave as if TLS were required, and a gateway whose only listeners are `ws://`, including a registration stored by an earlier release, MUST be refused with `GatewayClientError::PlainWsDisabled`, which names the address. The client MUST NOT make a plain-text connection in that case. A configuration file written before the field existed MUST load, with the default.

#### Scenario: A stored ws registration is refused
- **WHEN** a client with `allow_plain_ws` false loads a stored registration whose primary listener is `ws://1.2.3.4:9000` and which has no other listener
- **THEN** the connection attempt fails with `PlainWsDisabled` naming that address, and no TCP connection to port 9000 is opened

#### Scenario: A test network turns ws back on
- **WHEN** a client sets `allow_plain_ws` to true on a network whose gateways announce only `ws://`
- **THEN** it selects a gateway and connects over `ws://`, with the deprecation warning

#### Scenario: The ws fallback is skipped
- **WHEN** a client with `allow_plain_ws` false cannot open a TCP connection to any `wss://` listener of a gateway that also has a `ws://` fallback
- **THEN** the attempt fails and no connection to the `ws://` listener is made
