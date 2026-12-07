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

#### Scenario: A gateway without covered addresses gets no IP attempt
- **WHEN** a gateway, for example an older gateway, has hostname `gateway.example`, WSS port 9001 and an empty `wss_covered_ips`
- **THEN** the candidates are `["wss://gateway.example:9001"]`

#### Scenario: A covered address the node does not announce is ignored
- **WHEN** a gateway announces address `1.2.3.4` and covered address `5.6.7.8`, and has no hostname
- **THEN** there is no `wss://` candidate

#### Scenario: An IPv4-only certificate overrides the IPv6 preference
- **WHEN** a gateway announces `1.2.3.4` and `2001:db8::1`, covers only `1.2.3.4`, and the client prefers IPv6
- **THEN** the candidates are `["wss://1.2.3.4:9001"]`

### Requirement: A gateway has two listeners, tried in order

The client SHALL hold a gateway's listeners as `GatewayListeners { primary, fallback }` (`RoutingNode::entry_listeners`). When the gateway announces a covered address, `primary` SHALL be `wss://<covered ip>`, and `fallback` SHALL be `wss://<hostname>:<wss_port>` when the gateway has a hostname and the client does not set `no_hostname`, otherwise the `ws://` address of the first IP address in preference order. When the gateway announces no covered address, `primary` and `fallback` SHALL be the addresses the client used before this change. When connecting, the client SHALL try `primary`, then `fallback`, and SHALL use the first that connects.

#### Scenario: A covered address and a hostname
- **WHEN** a gateway has hostname `gateway.example`, covered address `1.2.3.4` and WSS port 9001
- **THEN** `primary` is `wss://1.2.3.4:9001` and `fallback` is `wss://gateway.example:9001`, with no `ws://` listener

#### Scenario: A covered address and no hostname
- **WHEN** a gateway has covered address `1.2.3.4`, WSS port 9001 and no hostname, or the client sets `no_hostname`
- **THEN** `primary` is `wss://1.2.3.4:9001` and `fallback` is `ws://1.2.3.4:9000`

#### Scenario: A gateway without covered addresses
- **WHEN** a gateway has hostname `gateway.example`, WSS port 9001 and no covered address
- **THEN** `primary` is `wss://gateway.example:9001` and `fallback` is `ws://1.2.3.4:9000`, as before this change

#### Scenario: A gateway without a WSS port
- **WHEN** a gateway announces no WSS port
- **THEN** `primary` is a `ws://` address

#### Scenario: The fallback is reached
- **WHEN** the primary listener refuses the TCP connection and the fallback accepts
- **THEN** the client connects through the fallback

### Requirement: A TLS-only client uses wss listeners only

When the client must use TLS (`must_use_tls`), `primary` SHALL be the first `wss://` candidate and `fallback` the second, `wss://<hostname>`, when there is one, with no `ws://` listener. When the client also sets `no_hostname`, it SHALL use the covered IP candidate only, and SHALL reject a gateway that has no covered IP candidate.

#### Scenario: A covered address and a hostname
- **WHEN** a gateway has hostname `gateway.example`, covered address `1.2.3.4` and WSS port 9001, and the client sets `must_use_tls`
- **THEN** `primary` is `wss://1.2.3.4:9001` and `fallback` is `wss://gateway.example:9001`

#### Scenario: A hostname and no covered address
- **WHEN** a gateway has hostname `gateway.example`, WSS port 9001 and no covered address, and the client sets `must_use_tls`
- **THEN** `primary` is `wss://gateway.example:9001` and there is no `fallback`

#### Scenario: Without hostnames, a covered address and a hostname
- **WHEN** a gateway has hostname `gateway.example`, covered address `1.2.3.4` and WSS port 9001, and the client sets `must_use_tls` and `no_hostname`
- **THEN** `primary` is `wss://1.2.3.4:9001` and there is no `fallback`

#### Scenario: Without hostnames, no covered address
- **WHEN** a gateway has hostname `gateway.example`, WSS port 9001 and no covered address, and the client sets `must_use_tls` and `no_hostname`
- **THEN** the client rejects the gateway

### Requirement: A client validates the certificate on a wss connection to an IP address

A client that connects to `wss://<ip>` SHALL validate the server certificate against the IP address, with the same trust roots it uses for hostnames.

#### Scenario: IPv4 and IPv6 connections validate
- **WHEN** a client connects to a hostless gateway at `wss://1.2.3.4:9001` or at `wss://[2001:db8::1]:9001`, and the gateway serves a trusted certificate for that address
- **THEN** the connection is established with certificate validation on
