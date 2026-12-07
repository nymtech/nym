# client-gateway-transport Spec Delta

## ADDED Requirements

### Requirement: A client builds wss candidates from covered addresses, then the hostname

For a gateway that announces a WSS port, the client SHALL build its `wss://` candidates (`RoutingNode::wss_entry_addresses`) in this order: first one covered IP address, then `wss://<hostname>:<wss_port>` when the gateway has a hostname. An IP address is usable only when it is in `wss_covered_ips` AND in the gateway's announced addresses. Among the usable addresses the client SHALL apply the same IPv4 or IPv6 preference rule it applies to `ws://` addresses. An IP candidate MUST be formatted through a socket address, so that an IPv6 address has brackets. A gateway that announces no WSS port has no `wss://` candidate.

#### Scenario: A hostless covered gateway
- **WHEN** a gateway announces address `1.2.3.4`, covered address `1.2.3.4`, WSS port 9001 and no hostname
- **THEN** the candidates are `["wss://1.2.3.4:9001"]`

#### Scenario: An IPv6 candidate has brackets
- **WHEN** a gateway covers `1.2.3.4` and `2001:db8::1` and the client prefers IPv6
- **THEN** the candidates are `["wss://[2001:db8::1]:9001"]`

#### Scenario: A hostname gateway gets no IP attempt
- **WHEN** a gateway has hostname `gateway.example`, WSS port 9001 and an empty `wss_covered_ips`
- **THEN** the candidates are `["wss://gateway.example:9001"]`

#### Scenario: A covered address the node does not announce is ignored
- **WHEN** a gateway announces address `1.2.3.4` and covered address `5.6.7.8`, and has no hostname
- **THEN** there is no `wss://` candidate

#### Scenario: An IPv4-only certificate overrides the IPv6 preference
- **WHEN** a gateway announces `1.2.3.4` and `2001:db8::1`, covers only `1.2.3.4`, and the client prefers IPv6
- **THEN** the candidates are `["wss://1.2.3.4:9001"]`

### Requirement: A gateway has up to three listeners, tried in order

The client SHALL hold a gateway's listeners as `GatewayListeners { primary, tls_fallback, fallback }` (`RoutingNode::entry_listeners`). When the gateway has `wss://` candidates, `primary` SHALL be the first, `tls_fallback` the second when there is one, and `fallback` the plain `ws://` address. When it has none, `primary` and `fallback` SHALL be the `ws://` addresses the client uses today. When connecting, the client SHALL try `primary`, then `tls_fallback`, then `fallback`, and SHALL use the first that connects.

#### Scenario: A covered address and a hostname
- **WHEN** a gateway has hostname `gateway.example`, covered address `1.2.3.4` and WSS port 9001
- **THEN** `primary` is `wss://1.2.3.4:9001`, `tls_fallback` is `wss://gateway.example:9001` and `fallback` is `ws://1.2.3.4:9000`

#### Scenario: A gateway without a WSS port
- **WHEN** a gateway announces no WSS port
- **THEN** `primary` is a `ws://` address and `tls_fallback` is absent

#### Scenario: The third listener is reached
- **WHEN** the first two listeners refuse the TCP connection and the third accepts
- **THEN** the client connects through the third listener

### Requirement: Stored gateway registrations survive the new listener slot

The client's gateway store SHALL persist `tls_fallback` in a new nullable column, added by a migration. A registration stored before this change MUST load with `tls_fallback` absent and its other listeners unchanged.

#### Scenario: An old client database loads
- **WHEN** a client built after this change opens a gateway store written before it
- **THEN** every stored gateway loads, with no `tls_fallback`

### Requirement: A client validates the certificate on a wss connection to an IP address

A client that connects to `wss://<ip>` SHALL validate the server certificate against the IP address, with the same trust roots it uses for hostnames.

#### Scenario: IPv4 and IPv6 connections validate
- **WHEN** a client connects to a hostless gateway at `wss://1.2.3.4:9001` or at `wss://[2001:db8::1]:9001`, and the gateway serves a trusted certificate for that address
- **THEN** the connection is established with certificate validation on
