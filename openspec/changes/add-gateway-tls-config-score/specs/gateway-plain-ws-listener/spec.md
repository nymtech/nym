# gateway-plain-ws-listener Spec Delta

## ADDED Requirements

### Requirement: An operator can bind the plain ws listener to localhost

The ansible nym role SHALL offer a setting `ws_localhost_only`. When it is true and nginx serves a valid WSS certificate on the gateway, the role SHALL start nym-node with `--entry-bind-address 127.0.0.1:9000`, so that the plain client WebSocket listener is not reachable from the public internet. The manual path SHALL offer the same through the environment variable `WS_LOCALHOST_ONLY` of `nym-node-install.sh` and the flag `--ws-localhost-only` of `nym-node-cli.py`. The nginx WSS proxy SHALL point at `http://127.0.0.1:9000` in every case. The setting MUST work through the bind address and MUST NOT depend on a firewall rule, so that it has the same effect on hosts where the Network Tunnel Manager owns the firewall.

#### Scenario: The listener moves to localhost
- **WHEN** the role runs with `ws_localhost_only: true` on a gateway that serves a valid WSS certificate
- **THEN** `ss -ltn` shows the client listener on `127.0.0.1:9000` only, a connection to `<public-ip>:9000` from another machine fails, and a client still connects over `wss://` on port 9001

#### Scenario: WSS keeps working through nginx
- **WHEN** the listener is bound to `127.0.0.1:9000`
- **THEN** nginx reaches it and `openssl s_client -connect <HOSTNAME>:9001` prints `Verify return code: 0 (ok)`

### Requirement: The listener stays public until a valid WSS certificate is served

When `ws_localhost_only` is true and nginx does not serve a valid WSS certificate for the gateway's hostname, or for its public IP address when it has no hostname, the role and the scripts MUST leave the listener on its public bind address and SHALL print a message that says so and tells the operator to run again after the certificate is issued. A TLS handshake alone does not prove the path, so the role and `nym-node-install.sh` SHALL also send a WebSocket upgrade request through nginx on the WSS port and SHALL move the listener only when it returns status `101`. After the listener moves to `127.0.0.1:9000`, the role SHALL repeat the upgrade request; when it does not return `101`, the role SHALL set the listener back to its public bind address, restart `nym-node` and fail the host. A gateway MUST NOT lose its only client path through this setting.

#### Scenario: First deploy before the certificate exists
- **WHEN** the role runs with `ws_localhost_only: true` on a gateway that has no certificate yet
- **THEN** the listener stays on `[::]:9000`, the message is printed, and the play succeeds

#### Scenario: A failed upgrade after the move restores the public listener
- **WHEN** the listener moves to `127.0.0.1:9000` and the WebSocket upgrade request through nginx then does not return status `101`
- **THEN** the role sets the listener back to `[::]:9000`, restarts `nym-node`, and fails the host with a message that says so

### Requirement: Every announced address is reachable over a transport the gateway announces

A gateway MUST NOT announce an address that is unreachable over every client transport it announces. When the plain client WebSocket listener is bound to localhost, every address the gateway announces MUST be covered by its WSS certificate. A gateway that announces a wss port must already have an IP certificate that covers every announced address, or no IP certificate (capability `gateway-ip-certificates`), and clients try `wss://` at an announced address first.

The ansible nym role SHALL refuse `ws_localhost_only` while the IP certificate does not cover every announced address (`public_ip`, and `public_ipv6` when set), as the role's `ip_cert_covered` fact records it: the play MUST fail for that host with a message that names each uncovered address, and the listener MUST stay on its public bind address. `setup-nginx-proxy-wss.sh` (with `WS_LOCALHOST_ONLY=true`) and `nym-node-cli.py` (with `--ws-localhost-only`) SHALL make the same check, print the same message, exit with a non-zero status and leave the listener public.

#### Scenario: An IPv4-only certificate with an announced IPv6 address is refused
- **WHEN** the role runs with `ws_localhost_only: true` on a gateway that announces `1.2.3.4` and `2001:db8::1` and whose certificate covers only `1.2.3.4`
- **THEN** the play fails for that host, the message names `2001:db8::1`, and the client listener is still public

#### Scenario: The same gateway passes after it stops announcing the uncovered address
- **WHEN** the operator removes `public_ipv6` from the inventory of that gateway and runs the role again
- **THEN** the play passes and the client listener is on `127.0.0.1:9000`

#### Scenario: The same gateway passes after the certificate covers both addresses
- **WHEN** the operator opens `tcp/80` on the IPv6 address and the role gets a certificate that covers both addresses
- **THEN** the play passes and the client listener is on `127.0.0.1:9000`

#### Scenario: The manual tools refuse the same case
- **WHEN** an operator runs `nym-node-cli.py install --ws-localhost-only --public-ip 1.2.3.4 --public-ipv6 2001:db8::1` on a gateway whose certificate covers only `1.2.3.4`
- **THEN** the tool exits with a non-zero status, names `2001:db8::1`, and does not change the node's bind address

### Requirement: Default exposure of the plain ws listener

The plain client WebSocket listener SHALL be public by default: `ws_localhost_only` defaults to `false`, and `WS_LOCALHOST_ONLY` and `--ws-localhost-only` are off unless the operator sets them. The operator decides when to close it, because closing it cuts off clients that reach the gateway over `ws://`.

#### Scenario: An operator who changes nothing keeps ws public
- **WHEN** the role runs with no `ws_localhost_only` in the inventory
- **THEN** the client listener is bound as before this change and accepts `ws://` connections from the public internet

### Requirement: nginx forwards the client address and nym-node trusts it only from a loopback peer

The nginx WSS vhost and HTTPS vhost that the role and `setup-nginx-proxy-wss.sh` write SHALL send the client address to nym-node with `proxy_set_header X-Real-IP $remote_addr;`. nym-node SHALL read `X-Real-IP` from the WebSocket upgrade request, and no other header, and SHALL use its value as the connection's peer address only when the TCP peer of the connection is a loopback address (an IPv4-mapped loopback address included) and the value parses as an IP address. In every other case nym-node MUST keep the TCP peer address. The forwarded address MUST NOT be a ground for the monitor exemption or for any other authorisation, which stay keyed on the identity that the registration handshake proves.

#### Scenario: A client behind nginx is recorded with its own address
- **WHEN** a client at `203.0.113.7` connects over `wss://` and nginx on the gateway proxies the upgrade from `127.0.0.1` with `X-Real-IP: 203.0.113.7`
- **THEN** the connection's peer address is `203.0.113.7`

#### Scenario: A public client cannot spoof an address
- **WHEN** a client at `198.51.100.9` connects to the public `ws://` port and sends `X-Real-IP: 203.0.113.7`
- **THEN** the connection's peer address is `198.51.100.9`

#### Scenario: A missing or invalid header keeps the TCP peer
- **WHEN** a connection from `127.0.0.1` carries no `X-Real-IP` header, or a value that is not an IP address
- **THEN** the connection's peer address is the TCP peer

### Requirement: A gateway with the listener on localhost stays measurable by the network monitor

A gateway that binds its plain client WebSocket listener to localhost SHALL accept the network monitor agent's client session on its WSS port, through nginx, and SHALL grant that session the monitor exemption by its announced on-chain identity exactly as it does on the plain listener. The `ws_localhost_only` setting and its script equivalents MUST NOT be released before the agent's `wss://` session (capability `nym-network-monitor`) and the forwarded-address handling are live.

#### Scenario: A wss-only gateway is still measured as live
- **WHEN** a healthy gateway that serves a valid WSS certificate sets `ws_localhost_only`, and an epoch of network monitor runs completes
- **THEN** its gateway liveness runs pass over `wss://`, and its results do not fall because the public `ws://` listener is closed

### Requirement: Operators get an upgrade guide with a validation step

The operator changelog SHALL carry an upgrade guide for this change with a "Manual steps" tab and an "Ansible" tab. Each tab MUST start with a check that WSS works before the listener is closed, and MUST end in a validation step with exact commands and expected output. The guide MUST NOT state penalty values or dates.

#### Scenario: The guide tells the operator how to confirm the change
- **WHEN** an operator follows either tab to the end
- **THEN** the validation step has run `ss -lntup | grep -E ':9000|:9001'` and the operator has seen `nym-node` on `127.0.0.1:9000` and `nginx` on `tcp/9001`
