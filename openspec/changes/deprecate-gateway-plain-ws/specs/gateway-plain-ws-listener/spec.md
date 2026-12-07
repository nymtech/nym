# gateway-plain-ws-listener Spec Delta

## MODIFIED Requirements

### Requirement: Default exposure of the plain ws listener

The plain client WebSocket listener SHALL be bound to localhost by default on a gateway that serves a valid WSS certificate: `ws_localhost_only` defaults to `true`, `WS_LOCALHOST_ONLY` defaults to `true` in `nym-node-install.sh`, and `nym-node-cli.py` binds to localhost unless the operator passes `--public-ws`. A gateway that announces an address its certificate does not cover MUST be refused under the same default, because every announced address must be covered by the certificate, with a failed run and the message that names the address, as the requirement "Every announced address is reachable over a transport the gateway announces" states. A gateway that does not serve a valid WSS certificate MUST keep its public listener under the same default, as the requirement "The listener stays public until a valid WSS certificate is served" states. An operator MAY keep the listener public by setting `ws_localhost_only: false`, `WS_LOCALHOST_ONLY=false` or `--public-ws`.

When the listener is bound to localhost, the tooling SHALL stop opening `tcp/9000`: the ansible role removes its UFW rule for port 9000, `nym-node-cli.py` leaves `9000/tcp` out of its UFW list, and the Network Tunnel Manager leaves 9000 out of the TCP ports it opens and removes an existing accept rule for it.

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

#### Scenario: The firewall no longer opens 9000
- **WHEN** the Network Tunnel Manager configures the firewall on a gateway after this change
- **THEN** it does not open `tcp/9000` and removes an accept rule for it that an earlier run added

#### Scenario: A gateway on the default is still measured as live
- **WHEN** a healthy gateway follows the default and an epoch of network monitor runs completes
- **THEN** its gateway liveness runs pass over `wss://`, and its results do not fall because the public `ws://` listener is closed

## ADDED Requirements

### Requirement: Operators get an upgrade guide for the removal of public ws

The operator changelog SHALL carry an upgrade guide for this change with a "Manual steps" tab and an "Ansible" tab. Each tab MUST end in a validation step with exact commands and expected output, MUST state that `tcp/9000` can be closed at the provider, and MUST state what a gateway without a certificate has to do to stay reachable for clients.

#### Scenario: The guide tells the operator how to confirm the change
- **WHEN** an operator follows either tab to the end
- **THEN** the validation step has shown `nym-node` on `127.0.0.1:9000`, `nginx` on `tcp/9001`, and a failed connection to `<public-ip>:9000` from another machine
