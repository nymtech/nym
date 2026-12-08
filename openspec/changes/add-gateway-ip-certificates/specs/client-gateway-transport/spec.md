# client-gateway-transport Spec Delta

## ADDED Requirements

### Requirement: A client builds one ordered list of listeners from the address family setting

A client SHALL hold a gateway's listeners as one ordered list of up to six URLs, in place of the two slots `primary` and `fallback`. This applies to the SDK, the native clients, the wasm client and NymVPN. A client setting, `address family`, SHALL select the announced addresses that the list uses, with three values: `IPv4 only` (the default), `IPv4 and IPv6`, and `IPv6 only`. The setting is client configuration only: no wire field and no announcement field changes. During the transition (while gateways still serve `ws://`) the list SHALL be:

- `IPv4 only`: `wss://<IPv4>`, `wss://<hostname>`, `ws://<IPv4>`, `ws://<hostname>`.
- `IPv4 and IPv6`: `wss://[<IPv6>]`, `wss://<IPv4>`, `wss://<hostname>`, `ws://[<IPv6>]`, `ws://<IPv4>`, `ws://<hostname>`.
- `IPv6 only`: `wss://[<IPv6>]`, `wss://<hostname>`, `ws://[<IPv6>]`, `ws://<hostname>`.

`<IPv4>` and `<IPv6>` are the first announced address of that family. `wss://` entries use the announced WSS port and `ws://` entries the announced plain websocket port. An IP entry MUST be formatted through a socket address, so that an IPv6 address has brackets. An entry MUST be left out when the gateway does not announce it: no address of that family, no WSS port (no `wss://` entries), or no hostname. A client that sets `no_hostname` MUST have no hostname entries. A client that sets `must_use_tls` MUST have no `ws://` entries. A wasm client on an HTTPS page MUST have no `ws://` entries. The `ws://` entries are removed by `deprecate-gateway-plain-ws`. A gateway with a hostname that has no valid IP address certificate costs the client one failed TLS handshake on `wss://<ip>` before it uses the hostname; this lasts until the gateway has an IP address certificate, and the config score penalty of `add-gateway-tls-config-score` moves operators there.

#### Scenario: The default setting on a gateway with two addresses and a hostname
- **WHEN** a gateway announces `1.2.3.4`, `2001:db8::1`, hostname `gateway.example`, WSS port 9001 and websocket port 9000, and the client uses the default `IPv4 only`
- **THEN** the list is `wss://1.2.3.4:9001`, `wss://gateway.example:9001`, `ws://1.2.3.4:9000`, `ws://gateway.example:9000`

#### Scenario: IPv4 and IPv6 puts IPv6 first
- **WHEN** the same gateway is used with `IPv4 and IPv6`
- **THEN** the list is `wss://[2001:db8::1]:9001`, `wss://1.2.3.4:9001`, `wss://gateway.example:9001`, `ws://[2001:db8::1]:9000`, `ws://1.2.3.4:9000`, `ws://gateway.example:9000`

#### Scenario: IPv6 only has no IPv4 entry
- **WHEN** the same gateway is used with `IPv6 only`
- **THEN** the list is `wss://[2001:db8::1]:9001`, `wss://gateway.example:9001`, `ws://[2001:db8::1]:9000`, `ws://gateway.example:9000`

#### Scenario: A gateway with two addresses and no hostname, for each setting
- **WHEN** a gateway announces `1.2.3.4` and `2001:db8::1`, WSS port 9001 and no hostname
- **THEN** the `wss://` part of the list is `wss://1.2.3.4:9001` with `IPv4 only`, `wss://[2001:db8::1]:9001` then `wss://1.2.3.4:9001` with `IPv4 and IPv6`, and `wss://[2001:db8::1]:9001` with `IPv6 only`

#### Scenario: A client without hostnames
- **WHEN** a client that sets `no_hostname` uses the default setting with a gateway that announces `1.2.3.4`, a hostname and WSS port 9001
- **THEN** the list is `wss://1.2.3.4:9001`, `ws://1.2.3.4:9000`

#### Scenario: A gateway without a WSS port
- **WHEN** a gateway announces `1.2.3.4`, websocket port 9000 and no WSS port, and the client uses the default setting
- **THEN** the list has no `wss://` entry and starts with `ws://1.2.3.4:9000`

#### Scenario: A gateway with only one address family
- **WHEN** a gateway announces only `1.2.3.4` and WSS port 9001, and the client uses `IPv4 and IPv6`
- **THEN** the list has no IPv6 entry and starts with `wss://1.2.3.4:9001`

### Requirement: The client tries the entries in order and moves on after any error

When connecting, the client SHALL try the entries of the list in order and SHALL use the first that connects. Any error on an entry, a TCP error or a TLS error, MUST move the client to the next entry. Each entry MUST have its own connect timeout, which covers the TCP connect, the TLS handshake and the WebSocket upgrade, and a timeout MUST count as an error. The wasm client MUST connect through the same list.

#### Scenario: A refused entry moves to the next
- **WHEN** the first entry refuses the TCP connection and the second accepts
- **THEN** the client connects through the second entry

#### Scenario: A certificate failure on the IP address moves to the hostname
- **WHEN** a gateway with a hostname has no IP address certificate, so the TLS handshake on `wss://<ip>` fails
- **THEN** the client connects through `wss://<hostname>`

#### Scenario: A certificate failure moves to ws for a client without hostnames
- **WHEN** a client that sets `no_hostname` gets a certificate failure on `wss://<ip>` during the transition
- **THEN** the client connects through `ws://<ip>`

#### Scenario: An entry that accepts no connection times out
- **WHEN** the first entry drops the TCP SYN packets and the second entry works
- **THEN** the client gives up on the first entry at its connect timeout and connects through the second

### Requirement: Stored listener lists stay readable by older binaries

The native gateway store, the wasm store and the init output SHALL keep the first two entries of the list in the existing `gateway_listener` and `fallback_listener` fields, and SHALL store entries 3 to 6 in a new nullable column or field, so that an older binary still reads a valid pair. `fallback_listener` MUST hold one URL. When the client reads a stored list, it MUST apply the current `address family` setting and the current phase rule.

#### Scenario: A row from before this change
- **WHEN** a client reads a stored gateway written before this change
- **THEN** it reads a list of two entries

#### Scenario: An older binary reads a row from this change
- **WHEN** an older binary reads a stored gateway with six entries
- **THEN** it reads a valid pair from `gateway_listener` and `fallback_listener` and ignores the new column

### Requirement: A client validates the certificate on a wss connection to an IP address

A client that connects to `wss://<ip>` SHALL validate the server certificate against the IP address, with the same trust roots it uses for hostnames.

#### Scenario: IPv4 and IPv6 connections validate
- **WHEN** a client connects to a hostless gateway at `wss://1.2.3.4:9001` or at `wss://[2001:db8::1]:9001`, and the gateway serves a trusted certificate for that address
- **THEN** the connection is established with certificate validation on
