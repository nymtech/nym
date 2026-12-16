# client-gateway-transport Spec Delta

## MODIFIED Requirements

### Requirement: The client tries the entries in order and moves on after any error

When connecting, the client SHALL try the entries of its listener list (`add-gateway-ip-certificates`) in order and SHALL use the first that connects. Any error on an entry, a TCP error or a TLS error, MUST move the client to the next entry, and each entry MUST have its own connect timeout. There are two states only. During the transition the list ends with the `ws://` entries, so an attacker who blocks the WSS port or tampers with TLS gets a `ws://` connection, and the deprecation warning is the signal. From the release that sets the default of `allow_plain_ws` to `false` (see "Plain ws is off by default"), the list MUST have no `ws://` entry; a step from `wss://<ip>` to `wss://<hostname>` after any error stays, because it is not a downgrade. There is no stage in which the client uses `ws://` only after a TCP failure.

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

When the client chooses a gateway itself, by latency or at random, and at least one candidate gateway has a `wss://` candidate address, the client SHALL choose only among those gateways. When no candidate has one and plain `ws://` is allowed, it SHALL choose among all candidates. When plain `ws://` is not allowed, a gateway that announces no WSS port MUST NOT be chosen as an entry gateway. When the caller requires TLS and no candidate has one, selection MUST fail with the existing "no WSS gateways" error. A gateway that the user names MUST NOT be filtered out by this preference. The filter reads the announcement, not a connection result: on a network with very few WSS gateways that are all down, such as a test network, random selection can pick a gateway that does not answer while a `ws://`-only gateway works. A chosen WSS gateway still has its `ws://` entries during the transition.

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

From the phase 5 release, which ships only after 80% or more of entry gateways pass the IP address certificate check of `add-gateway-tls-config-score` on every announced IP address for 4 weeks in a row, and whose date the changelog announces, the default of the client configuration field `allow_plain_ws` SHALL be `false`, and a client SHALL NOT connect to a gateway over `ws://` unless `allow_plain_ws` is set to true. With `allow_plain_ws` false, selection SHALL behave as if TLS were required, and the client SHALL drop the `ws://` entries from every list it dials: the list for a new registration, the connect list that it builds from the topology at start, and the stored list that key refresh dials. A new registration SHALL store the list built without `allow_plain_ws`, with its `ws://` entries unless `force_tls` is set, so that a registration made while `allow_plain_ws` is false is not stored as TLS required. A stored registration with a `ws://` listener therefore gets the gateway's `wss://` entries at start when the gateway now announces WSS. Before key refresh, the client SHALL read the gateway's current entry from nym-api and replace the stored list with the list built from it, so that key refresh also gets the `wss://` entries. The client SHALL build that stored list without `allow_plain_ws`, so that it keeps its `ws://` entries, and SHALL build it with TLS required when `force_tls` is set or when the current stored list has no `ws://` entry, so that a stored list without a `ws://` entry still means that TLS is required and stays TLS-only; `allow_plain_ws` removes `ws://` entries only from the list that the client dials; when the entry cannot be read, key refresh SHALL dial the stored list, filtered as above, and log a warning (added on 2026-12-14). When no `wss://` entry is left, the start and key refresh MUST fail with `ClientCoreError::NoUsableListener`, which names the gateway, and the client MUST NOT make a plain-text connection. Changed on 2026-12-10: the first version named a constant default and a new `nym-gateway-client` error for this case. A configuration file written before the field existed MUST load, with the default.

#### Scenario: A stored ws registration moves to wss
- **WHEN** a client with `allow_plain_ws` false loads a stored registration whose only listener is `ws://1.2.3.4:9000`, and the gateway's topology entry now announces WSS port 9001
- **THEN** the client connects to `wss://1.2.3.4:9001`, and no TCP connection to port 9000 is opened

#### Scenario: A stored ws registration without WSS is refused
- **WHEN** a client with `allow_plain_ws` false loads a stored registration whose only listener is `ws://1.2.3.4:9000`, and the gateway still announces no WSS port
- **THEN** the start fails with `NoUsableListener` naming that gateway, and no TCP connection to port 9000 is opened

#### Scenario: Key refresh of a stored ws registration moves to wss
- **WHEN** a client with `allow_plain_ws` false refreshes its keys with a stored list `ws://1.2.3.4:9000`, and nym-api now lists the gateway with WSS port 9001
- **THEN** the client stores `wss://1.2.3.4:9001` and `ws://1.2.3.4:9000`, refreshes its keys over `wss://1.2.3.4:9001`, and opens no TCP connection to port 9000

#### Scenario: A TLS-only registration stays TLS-only after refresh
- **WHEN** a client with `force_tls` false and `allow_plain_ws` true refreshes its keys with a stored list `wss://1.2.3.4:9001`, and nym-api lists the gateway with WSS port 9001 and plain websocket port 9000
- **THEN** the stored list after the rewrite is `wss://1.2.3.4:9001` only, and the client opens no TCP connection to port 9000

#### Scenario: Plain ws comes back for a refreshed registration
- **WHEN** a client whose stored list is `wss://1.2.3.4:9001`, `ws://1.2.3.4:9000` after the scenario "Key refresh of a stored ws registration moves to wss" later sets `allow_plain_ws` to true and cannot connect to `wss://1.2.3.4:9001`
- **THEN** it tries `ws://1.2.3.4:9000` from the stored list

#### Scenario: Key refresh does not dial ws
- **WHEN** a client with `allow_plain_ws` false refreshes its keys with a stored list `wss://1.2.3.4:9001`, `ws://1.2.3.4:9000`
- **THEN** it dials only `wss://1.2.3.4:9001`

#### Scenario: A registration with plain ws off keeps its ws entries in storage
- **WHEN** a client with `force_tls` false and `allow_plain_ws` false registers with a gateway that announces WSS port 9001 and plain websocket port 9000
- **THEN** it dials only `wss://1.2.3.4:9001`, and stores `wss://1.2.3.4:9001` and `ws://1.2.3.4:9000`

#### Scenario: A test network turns ws back on
- **WHEN** a client sets `allow_plain_ws` to true on a network whose gateways announce only `ws://`
- **THEN** it selects a gateway and connects over `ws://`, with the deprecation warning

#### Scenario: The ws entries are skipped
- **WHEN** a client with `allow_plain_ws` false cannot connect to any `wss://` entry of a gateway that also announces a plain websocket port
- **THEN** the attempt fails and no connection to the `ws://` listener is made
