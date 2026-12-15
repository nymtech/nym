# client-gateway-transport Spec Delta

## ADDED Requirements

### Requirement: A client builds one ordered list of listeners from the address family setting

A client SHALL hold a gateway's listeners as one ordered list of up to six URLs, in place of the two slots `primary` and `fallback`. This applies to the SDK, the native clients, the wasm client and NymVPN. A client setting, `address family`, SHALL select the announced addresses that the list uses; it does not filter the addresses that a hostname entry resolves to, so a hostname entry can connect over either family (stated on 2026-12-14), with three values: `IPv4 only` (the default), `IPv4 and IPv6`, and `IPv6 only`. The setting is client configuration only: no wire field and no announcement field changes. During the transition (while gateways still serve `ws://`) the list SHALL be:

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

When connecting, the client SHALL try the entries of the list in order and SHALL use the first that connects. Any error on an entry, a TCP error, a TLS error or a failed WebSocket upgrade, MUST move the client to the next entry. Each entry MUST have its own connect timeout, which covers the TCP connect, the TLS handshake and the WebSocket upgrade, and a timeout MUST count as an error. The timeout MUST be the same for every entry and every address family, 2 seconds by default, and registration and key refresh MUST use the configured value. The wasm client MUST connect through the same list.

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

### Requirement: The stored list keeps the two fields, and the connect list comes from the topology

The native gateway store, the wasm store and the init output SHALL keep the first entry of the list in `gateway_listener` and all other entries in `fallback_listener`, separated by single spaces, with no new column and no migration. A row with one URL in `fallback_listener` MUST read as a list of two. A stored list without a `ws://` entry MUST mean that the client registered with TLS required. A row written before #6249 by a client without `force_tls` can hold one `wss://` entry and no `ws://` entry; it reads as TLS required. That client had no `ws://` fallback before this change either, so its connections do not change. When the client starts, it SHALL build the connect list from the gateway's current topology entry with the current `address family`, `force_tls` and `no_hostname` settings, and MUST NOT add `ws://` entries when the stored list has none. Key refresh SHALL build the list in the same way from the gateway's current entry in the gateway list from nym-api. The refresh of expired published data SHALL follow the same rule: it SHALL store the gateway's current entry under the current settings, with no `ws://` entry when the stored list has none. When that list cannot be fetched or does not have the gateway, key refresh SHALL log a warning and dial the stored list as stored, without its `ws://` entries when TLS is required and without its hostname entries when `no_hostname` is set.

#### Scenario: A row from before this change
- **WHEN** a client reads a stored gateway written before this change
- **THEN** it reads a list of two entries

#### Scenario: A changed setting takes effect at the next start
- **WHEN** a client registered with the default `IPv4 only` is started with `IPv4 and IPv6`, and its gateway announces `1.2.3.4` and `2001:db8::1`
- **THEN** the connect list starts with `wss://[2001:db8::1]:9001`, built from the topology entry

#### Scenario: Key refresh after a dual-stack registration on an IPv4-only setting
- **WHEN** a client registered under `IPv4 and IPv6` refreshes its gateway keys with `IPv4 only`, and nym-api lists the gateway
- **THEN** it dials only the IPv4 entries, built from the gateway's current entry

#### Scenario: Key refresh when nym-api cannot be reached
- **WHEN** a client with a stored TLS-required list `wss://1.2.3.4:9001` refreshes its keys and the gateway list cannot be fetched
- **THEN** it logs a warning and dials `wss://1.2.3.4:9001` from the stored list

#### Scenario: The key refresh fallback makes no DNS query under no_hostname
- **WHEN** a client with `no_hostname` set refreshes its keys with a stored list `wss://1.2.3.4:9001`, `wss://gateway.example:9001`, and the gateway list cannot be fetched
- **THEN** it dials only `wss://1.2.3.4:9001`, and makes no DNS query

#### Scenario: A published data refresh keeps a TLS-only registration TLS-only
- **WHEN** a client with `force_tls` false and a stored list `wss://1.2.3.4:9001` refreshes its expired gateway details while the gateway announces WSS port 9001 and plain websocket port 9000
- **THEN** it stores `wss://1.2.3.4:9001` and no `ws://` entry

### Requirement: A client validates the certificate on a wss connection to an IP address

A client that connects to `wss://<ip>` SHALL validate the server certificate against the IP address, with the same trust roots it uses for hostnames.

#### Scenario: IPv4 and IPv6 connections validate
- **WHEN** a client connects to a hostless gateway at `wss://1.2.3.4:9001` or at `wss://[2001:db8::1]:9001`, and the gateway serves a trusted certificate for that address
- **THEN** the connection is established with certificate validation on
