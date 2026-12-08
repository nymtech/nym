# client-gateway-transport Spec Delta

## ADDED Requirements

### Requirement: A client that must use TLS builds wss listeners from an announced address, then the hostname

For a gateway that announces a WSS port, a client that sets `must_use_tls` SHALL build its `wss://` listeners with `RoutingNode::wss_entry_address_with_fallback(prefer_ipv6, no_hostname)`, which returns `(primary, fallback)`: `primary` is `wss://<ip>:<wss_port>` for one of the gateway's announced IP addresses, and `fallback` is `wss://<hostname>:<wss_port>` when the gateway has a hostname and the client does not set `no_hostname`. The client SHALL pick the first IPv6 address when it prefers IPv6 and the gateway announces one, otherwise the first announced address. An IP candidate MUST be formatted through a socket address, so that an IPv6 address has brackets. A gateway that announces no WSS port has no `wss://` listener. A gateway with a hostname that has no IP certificate yet costs the client one failed TLS handshake on `wss://<ip>` before it uses the hostname; this cost is accepted for the transition.

#### Scenario: A hostless gateway with a WSS port
- **WHEN** a gateway announces address `1.2.3.4`, WSS port 9001 and no hostname
- **THEN** `primary` is `wss://1.2.3.4:9001` and `fallback` is absent

#### Scenario: An IPv6 candidate has brackets
- **WHEN** a gateway announces `1.2.3.4` and `2001:db8::1` and WSS port 9001, has no hostname, and the client prefers IPv6
- **THEN** `primary` is `wss://[2001:db8::1]:9001`

#### Scenario: A hostname gateway gets an IP attempt first
- **WHEN** a gateway announces address `1.2.3.4`, hostname `gateway.example` and WSS port 9001
- **THEN** `primary` is `wss://1.2.3.4:9001` and `fallback` is `wss://gateway.example:9001`

### Requirement: A gateway has two listeners, tried in order

The client SHALL hold a gateway's listeners as `GatewayListeners { primary, fallback }`, built from `RoutingNode::ws_entry_address_with_fallback(prefer_ipv6, no_hostname)`, or from `RoutingNode::wss_entry_address_with_fallback(prefer_ipv6, no_hostname)` when the client sets `must_use_tls`. When the gateway announces a WSS port, `primary` SHALL be `wss://<announced ip>:<wss_port>`, and `fallback` SHALL be `wss://<hostname>:<wss_port>` when the gateway has a hostname and the client does not set `no_hostname`, otherwise `ws://<announced ip>:<ws_port>`, or no `fallback` when the client sets `must_use_tls`. When the gateway announces no WSS port, `primary` and `fallback` SHALL be the addresses the client used before this change. When connecting, the client SHALL try `primary`, then `fallback`, and SHALL use the first that connects.

#### Scenario: A WSS port and a hostname
- **WHEN** a gateway has hostname `gateway.example`, announced address `1.2.3.4` and WSS port 9001
- **THEN** `primary` is `wss://1.2.3.4:9001` and `fallback` is `wss://gateway.example:9001`, with no `ws://` listener

#### Scenario: A WSS port and no hostname
- **WHEN** a gateway has announced address `1.2.3.4`, WSS port 9001 and no hostname, or the client sets `no_hostname`
- **THEN** `primary` is `wss://1.2.3.4:9001` and `fallback` is `ws://1.2.3.4:9000`

#### Scenario: A gateway without a WSS port
- **WHEN** a gateway announces address `1.2.3.4` and no WSS port
- **THEN** `primary` and `fallback` are the `ws://` addresses the client used before this change

#### Scenario: The fallback is reached
- **WHEN** the primary listener refuses the TCP connection and the fallback accepts
- **THEN** the client connects through the fallback

### Requirement: A TLS-only client uses wss listeners only

When the client must use TLS (`must_use_tls`), it SHALL take `primary` and `fallback` from `RoutingNode::wss_entry_address_with_fallback`: `primary` is `wss://<announced ip>:<wss_port>` and `fallback` is `wss://<hostname>:<wss_port>` when there is a hostname, with no `ws://` listener. When the client also sets `no_hostname`, it SHALL use the IP listener only. It SHALL reject a gateway that announces no WSS port.

#### Scenario: A WSS port and a hostname
- **WHEN** a gateway has hostname `gateway.example`, announced address `1.2.3.4` and WSS port 9001, and the client sets `must_use_tls`
- **THEN** `primary` is `wss://1.2.3.4:9001` and `fallback` is `wss://gateway.example:9001`

#### Scenario: A WSS port and no hostname
- **WHEN** a gateway has announced address `1.2.3.4`, WSS port 9001 and no hostname, and the client sets `must_use_tls`
- **THEN** `primary` is `wss://1.2.3.4:9001` and there is no `fallback`

#### Scenario: Without hostnames, a WSS port and a hostname
- **WHEN** a gateway has hostname `gateway.example`, announced address `1.2.3.4` and WSS port 9001, and the client sets `must_use_tls` and `no_hostname`
- **THEN** `primary` is `wss://1.2.3.4:9001` and there is no `fallback`

#### Scenario: Without hostnames, no WSS port
- **WHEN** a gateway has hostname `gateway.example` and announces no WSS port, and the client sets `must_use_tls` and `no_hostname`
- **THEN** the client rejects the gateway

### Requirement: A client validates the certificate on a wss connection to an IP address

A client that connects to `wss://<ip>` SHALL validate the server certificate against the IP address, with the same trust roots it uses for hostnames.

#### Scenario: IPv4 and IPv6 connections validate
- **WHEN** a client connects to a hostless gateway at `wss://1.2.3.4:9001` or at `wss://[2001:db8::1]:9001`, and the gateway serves a trusted certificate for that address
- **THEN** the connection is established with certificate validation on
