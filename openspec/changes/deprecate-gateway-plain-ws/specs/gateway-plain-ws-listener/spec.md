# gateway-plain-ws-listener Spec Delta

## MODIFIED Requirements

### Requirement: Default exposure of the plain ws listener

The plain client WebSocket listener SHALL be bound to localhost by default on a gateway that serves a valid WSS certificate: `ws_localhost_only` defaults to `true`, `WS_LOCALHOST_ONLY` defaults to `true` in `nym-node-install.sh`, and `nym-node-cli.py` binds to localhost unless the operator passes `--public-ws`. A gateway that announces an address its certificate does not cover MUST be refused under the same default, because every announced address must be covered by the certificate, with a failed run and the message that names the address, as the requirement "Every announced address is reachable over a transport the gateway announces" states. A gateway that does not serve a valid WSS certificate MUST keep its public listener under the same default, as the requirement "The listener stays public until a valid WSS certificate is served" states. An operator MAY keep the listener public by setting `ws_localhost_only: false`, `WS_LOCALHOST_ONLY=false` or `--public-ws`.

Each firewall change SHALL depend on the effective bind address. Only when the listener is bound to `127.0.0.1:9000` SHALL the tooling stop opening `tcp/9000`: the ansible role removes its UFW rule for port 9000, `nym-node-cli.py` leaves `9000/tcp` out of its UFW list, and the Network Tunnel Manager leaves 9000 out of the TCP ports it opens and removes an existing accept rule for it. When the listener stays public (no valid certificate, `ws_localhost_only: false`, `WS_LOCALHOST_ONLY=false` or `--public-ws`), the tooling MUST keep `tcp/9000` open.

This default MUST NOT be released before the network monitor agent establishes its gateway sessions over `wss://` (capability `nym-network-monitor`) and the released nym-node takes the client address from `X-Real-IP` on a loopback peer. A gateway that follows the default MUST accept the agent's session on its WSS port through nginx and grant it the monitor exemption by its announced on-chain identity.

#### Scenario: An operator who changes nothing gets a localhost listener
- **WHEN** the role runs with no `ws_localhost_only` in the inventory on a gateway that serves a valid WSS certificate
- **THEN** the client listener is on `127.0.0.1:9000` only, `curl http://<public-ip>:9000/` from another machine fails to connect, and a client connects over `wss://`

#### Scenario: A gateway without a certificate keeps its public listener
- **WHEN** the role runs with the default on a gateway that has no certificate
- **THEN** the listener stays public and the role prints the message that says why

#### Scenario: An uncovered announced address fails the run under the default
- **WHEN** the role runs with no `ws_localhost_only` in the inventory on a gateway that announces `1.2.3.4` and `2001:db8::1` and whose certificate covers only `1.2.3.4`
- **THEN** the play fails for that host, the message names `2001:db8::1`, and the client listener is still public

#### Scenario: An operator keeps ws public on purpose
- **WHEN** an operator runs `nym-node-cli.py install --public-ws`
- **THEN** the listener stays public and `9000/tcp` stays in the UFW list

#### Scenario: The firewall no longer opens 9000 for a localhost listener
- **WHEN** the Network Tunnel Manager configures the firewall on a gateway whose `nym-node` listens on `127.0.0.1:9000`
- **THEN** it does not open `tcp/9000` and removes an accept rule for it that an earlier run added

#### Scenario: A public listener keeps its firewall rule
- **WHEN** the role, `nym-node-cli.py` or the Network Tunnel Manager runs on a gateway without a certificate, whose listener stays public
- **THEN** `tcp/9000` stays open, and a client from another machine still reaches `ws://<public-ip>:9000`

#### Scenario: A gateway on the default is still measured as live
- **WHEN** a healthy gateway follows the default and an epoch of network monitor runs completes
- **THEN** its gateway liveness runs pass over `wss://`, and its results do not fall because the public `ws://` listener is closed

## ADDED Requirements

### Requirement: Operators get an upgrade guide for the removal of public ws

The operator changelog SHALL carry an upgrade guide for this change with a "Manual steps" tab and an "Ansible" tab. Each tab MUST end in a validation step with exact commands and expected output, and MUST state what a gateway without a certificate has to do to stay reachable for clients. Only for a gateway whose listener is on `127.0.0.1:9000` MUST the guide state that `tcp/9000` can be closed at the provider and validate the localhost listener. For a gateway that keeps its public listener, the guide MUST give a separate check with its expected output. For a gateway that serves a certificate, the validation step MUST check the `wss://` path from another machine on each announced address, also for a gateway with a hostname, because a provider firewall is only visible from outside.

#### Scenario: The guide tells the operator how to confirm the change
- **WHEN** an operator of a gateway with a valid WSS certificate follows either tab to the end
- **THEN** the validation step has shown `nym-node` on `127.0.0.1:9000`, `nginx` on `tcp/9001`, a failed connection to `<public-ip>:9000` from another machine, and a valid `wss://` connection from another machine to each announced address

#### Scenario: A gateway that keeps its public listener
- **WHEN** an operator of a gateway without a certificate follows the Ansible tab
- **THEN** the guide tells them to keep `tcp/9000` open and shows the public `:9000` listener as the expected output
