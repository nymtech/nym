# What is the Nym node status system?

The node status system measures the health of Nym network nodes and publishes the results. It tests the dVPN capabilities of gateways first: WireGuard, the Lewes Protocol, SOCKS5 and exit-policy ports. It also measures mixnet routing and mixing performance. The probe does not test location: the API reads verified node locations from the geolocation contract. The dVPN gateway directories and the network dashboards read its results.

A test run goes through four steps. The node status API queues test runs for bonded gateways. An agent asks for a test run, and the API gives it the oldest queued run with ecash ticket material. The agent runs the gateway probe against the gateway and sends the signed result back. The API marks the run complete, then stores the result and the new score of the gateway, and serves the data on its public read endpoints. These writes are not one transaction, so a run marked complete does not prove that its result and score were stored.

## Who runs what

| Party | Runs | Controls |
|---|---|---|
| Operator of the node status API | `nym-node-status-api`, with its PostgreSQL database | The test run queue, the ecash ticketbooks, and the list of agent keys (`agent_key_list`) that the API accepts |
| Agent operator | `nym-node-status-agent` | The machine that runs the probe. The API accepts the results of an agent only when its ed25519 key is on the list |
| Gateway operator | The gateway under test | The gateway. A gateway operator can also run `nym-gateway-probe` directly, with no API, and gets the same result as JSON |

## The stack in one paragraph

All parts are Rust. `nym-gateway-probe` is a Unix-only command and library that connects to a gateway and tests the mixnet, WireGuard, Lewes Protocol, SOCKS5 and TCP port paths. `nym-node-status-api` is a long-running axum service: it reads the directory (`nym-api`) and the chain (`nyxd`), keeps the network state in PostgreSQL through `sqlx`, serves an HTTP read API, and queues test runs. `nym-node-status-agent` is a command that asks for a test run, runs the probe in the same process, and sends the result. `nym-node-status-client` is the HTTP client library that both use: it defines the requests between agent and API, which the agent signs with ed25519 over a bincode encoding.

## Sources
- `nym-gateway-probe/src/`
- `nym-node-status-api/nym-node-status-api/src/` (`cli/mod.rs` for `agent_key_list`, `http/server.rs`)
- `nym-node-status-api/nym-node-status-agent/src/`
- `nym-node-status-api/nym-node-status-client/src/`
- `openspec/specs/architecture/spec.md`, Technical Notes
- The OpenSpec spec `overview` (requirement NYM-REQ-00467, retired), which this page replaces
