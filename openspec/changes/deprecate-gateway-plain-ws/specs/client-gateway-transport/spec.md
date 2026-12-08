# client-gateway-transport Spec Delta

## MODIFIED Requirements

### Requirement: The client tries the entries in order and moves on after any error

When connecting, the client SHALL try the entries of its listener list (`add-gateway-ip-certificates`) in order and SHALL use the first that connects. Any error on an entry, a TCP error or a TLS error, MUST move the client to the next entry, and each entry MUST have its own connect timeout. There are two states only. During the transition the list ends with the `ws://` entries, so an attacker who blocks the WSS port or tampers with TLS gets a `ws://` connection, and the deprecation warning is the signal. From the release that sets `DEFAULT_ALLOW_PLAIN_WS` to `false` (see "Plain ws is off by default"), the list MUST have no `ws://` entry; a step from `wss://<ip>` to `wss://<hostname>` after any error stays, because it is not a downgrade. There is no stage in which the client uses `ws://` only after a TCP failure.

#### Scenario: A certificate failure during the transition
- **WHEN** a client that sets `no_hostname` gets a certificate failure on `wss://1.2.3.4:9001` during the transition
- **THEN** it connects through `ws://1.2.3.4:9000` and logs the deprecation warning

#### Scenario: A certificate failure after phase 5 moves to the hostname, never to ws
- **WHEN** a client with `allow_plain_ws` false gets a certificate failure on `wss://1.2.3.4:9001` of a gateway with hostname `gateway.example`
- **THEN** it tries `wss://gateway.example:9001` and makes no `ws://` connection

#### Scenario: Two addresses and no hostname after phase 5, IPv4 only
- **WHEN** a gateway announces `1.2.3.4` and `2001:db8::1`, WSS port 9001 and no hostname, `allow_plain_ws` is false, and the client uses the default `IPv4 only`
- **THEN** the list is `wss://1.2.3.4:9001`

#### Scenario: Two addresses and no hostname after phase 5, IPv4 and IPv6
- **WHEN** the same gateway is used with `IPv4 and IPv6`
- **THEN** the list is `wss://[2001:db8::1]:9001`, then `wss://1.2.3.4:9001`

#### Scenario: Two addresses and no hostname after phase 5, IPv6 only
- **WHEN** the same gateway is used with `IPv6 only`
- **THEN** the list is `wss://[2001:db8::1]:9001`

## ADDED Requirements

### Requirement: Every plain ws connection logs a deprecation warning

Before each connection attempt to a listener with scheme `ws`, the client SHALL log a warning that names the address, states that the connection has no TLS and that `ws://` is deprecated, and tells the user to choose a gateway that announces `wss://`. It MUST NOT log this warning for a `wss://` listener.

#### Scenario: A step to ws is logged
- **WHEN** a client moves to its entry `ws://1.2.3.4:9000`
- **THEN** a warning that contains that address and the word "deprecated" is logged

#### Scenario: A wss connection is not logged as deprecated
- **WHEN** a client connects to `wss://1.2.3.4:9001`
- **THEN** no deprecation warning is logged

### Requirement: Gateway selection prefers gateways that announce WSS

When the client chooses a gateway itself, by latency or at random, and at least one candidate gateway has a `wss://` candidate address, the client SHALL choose only among those gateways. When no candidate has one and plain `ws://` is allowed, it SHALL choose among all candidates. When plain `ws://` is not allowed, a gateway that announces no WSS port MUST NOT be chosen as an entry gateway. When the caller requires TLS and no candidate has one, selection MUST fail with the existing "no WSS gateways" error. A gateway that the user names MUST NOT be filtered out by this preference.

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

From the phase 5 release, which ships only after 80% or more of entry gateways pass the IP address certificate check of `add-gateway-tls-config-score` on every announced IP address for 4 weeks in a row, and whose date the changelog announces, `DEFAULT_ALLOW_PLAIN_WS` SHALL be `false`, and a client SHALL NOT connect to a gateway over `ws://` unless the configuration field `allow_plain_ws` is set to true. With `allow_plain_ws` false, selection SHALL behave as if TLS were required, the client SHALL drop the `ws://` entries from every list, also from a list read from storage, and a gateway whose only listeners are `ws://`, including a registration stored by an earlier release, MUST be refused with `GatewayClientError::PlainWsDisabled`, which names the address. The client MUST NOT make a plain-text connection in that case. A configuration file written before the field existed MUST load, with the default.

#### Scenario: A stored ws registration is refused
- **WHEN** a client with `allow_plain_ws` false loads a stored registration whose primary listener is `ws://1.2.3.4:9000` and which has no other listener
- **THEN** the connection attempt fails with `PlainWsDisabled` naming that address, and no TCP connection to port 9000 is opened

#### Scenario: A test network turns ws back on
- **WHEN** a client sets `allow_plain_ws` to true on a network whose gateways announce only `ws://`
- **THEN** it selects a gateway and connects over `ws://`, with the deprecation warning

#### Scenario: The ws entries are skipped
- **WHEN** a client with `allow_plain_ws` false cannot connect to any `wss://` entry of a gateway that also announces a plain websocket port
- **THEN** the attempt fails and no connection to the `ws://` listener is made
