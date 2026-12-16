# network-monitor-five-hop-liveness Spec Delta

## MODIFIED Requirements

### Requirement: A route session is an ordinary client session without the monitor exemption

Each gateway of a route run SHALL be used through one client session of its own, opened with a client identity generated for that session and never with the agent's announced identity, so that the gateway grants it no monitor exemption. The session MUST register with the gateway and obtain bandwidth the way a client configured without tickets does. The active set MUST come from nym-api as a client learns it, with the client stack's default topology settings, and MUST NOT be taken from the orchestrator. It MUST be read once per route run, when the run starts, and every session of the run MUST use that one reading for every packet it sends, so that the sessions of a run name one epoch and draw from the same layers.

The session SHALL reach its gateway exactly as a default client does. It MUST derive the gateway's websocket endpoint from the run's reading of the topology, through the client stack's own selection of a gateway's listeners with its default settings, and MUST NOT be given an address by the orchestrator. Under those defaults that is the ordered listener list of the `client-gateway-transport` capability with the default `address family` setting (`IPv4 only`): `wss://` at the announced IPv4 address, then `wss://` at the hostname when the gateway has one, then the same entries on the plain websocket port while gateways still serve `ws://`. A gateway that announces no WSS port has only the plain websocket entries. The session MUST NOT dial IPv6 address entries: it measures mixnet routes, and a gateway's IPv6 faults would mix into the route figures. The `address family` setting selects announced addresses only. A hostname entry connects to the addresses that the resolver returns, of either family, so a route session that reaches the hostname entry can connect over IPv6. It reaches that entry only after the IPv4 address entry failed, or when the gateway announces no IPv4 address. The agent's gateway tests dial each gateway over IPv4 and IPv6, and the TLS check of `add-gateway-tls-config-score` covers every announced address.

Because the client's default topology settings apply, a mixnode whose performance as nym-api reports it is below the client's default minimum is left out of the topology, as it is for clients. A session does not route through it, so that mixnode gets no test message from the session and, if no session of an epoch crosses it, no five-hop liveness for that epoch.

A session SHALL send for a time drawn uniformly at random between two thirds and four thirds of the configured sending duration, wait for packets and acks still in flight until every one is back or the configured straggler time has passed, ask the gateway to forget the client, and close. The draw exists so that a route session has no fixed length for a mixnode to recognise.

A session that cannot connect, register, obtain bandwidth or build routes (the gateway is missing from the client's topology, or a layer is empty) MUST report an error and no records. The other sessions of the run are unaffected. When the run cannot read the active set, no session starts, and every session of the run is submitted with that error.

Working without the exemption is what lets the same test run as a plain client by anyone, and what a later move to real tickets needs.

#### Scenario: A session uses a fresh identity
- **WHEN** an agent runs two sessions, in one run or in two
- **THEN** each registers under an identity of its own, and neither is the agent's announced identity

#### Scenario: A session reaches its gateway as a client does
- **WHEN** a session's gateway announces an IPv4 address, a hostname and no WSS port
- **THEN** the session connects to `ws://` at the IPv4 address on the gateway's plain client websocket port, and tries the hostname if that fails

#### Scenario: A session uses wss where a client does
- **WHEN** a session's gateway announces a WSS port
- **THEN** the session connects to `wss://` at an announced address first, as a default client does

#### Scenario: A mixnode clients avoid is not routed through
- **WHEN** an active mixnode's performance at nym-api is below the client's default minimum
- **THEN** no test packet or ack of the session crosses it

#### Scenario: A refused bandwidth claim fails the session alone
- **WHEN** one gateway of a run refuses the session's bandwidth claim
- **THEN** that session reports an error and no records, and the run's other sessions send as usual

#### Scenario: The gateway is asked to forget the client
- **WHEN** a session finishes
- **THEN** it asks its gateway to forget the client before closing, so the gateway keeps no keys, bandwidth or stored messages for it

#### Scenario: Session length varies
- **WHEN** the sending duration is configured as 45 seconds
- **THEN** each session sends for a time between 30 and 60 seconds, drawn for that session

#### Scenario: The wait ends once everything is back
- **WHEN** every payload and ack of a session has come back before its straggler time has passed
- **THEN** the session stops waiting at once
