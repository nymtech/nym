# gateway-tls-announcement Spec Delta

## ADDED Requirements

### Requirement: nym-node announces the covered addresses and the HTTPS port

nym-node SHALL carry two fields in the `mixnet_websockets` section of its self-described HTTP API: `wss_covered_ips`, a list of IP addresses that the WSS certificate covers, and `https_port`, the port that serves the node's REST API over HTTPS. The operator sets them with `--announce-wss-covered-ips` (comma-separated, environment variable `NYMNODE_ENTRY_ANNOUNCE_WSS_COVERED_IPS`) and `--announce-https-port` (environment variable `NYMNODE_ENTRY_ANNOUNCE_HTTPS_PORT`), stored as `announce_wss_covered_ips` and `announce_https_port` in the gateway tasks configuration. Both fields MUST have a default (an empty list and no port), so that a configuration file and a response written before this change still parse. No bond field changes.

#### Scenario: The fields appear in the self-description
- **WHEN** a node starts with `--announce-wss-port 9001 --announce-wss-covered-ips 1.2.3.4,2001:db8::1 --announce-https-port 8443`
- **THEN** its `mixnet-websockets` response has `wss_covered_ips` with both addresses and `https_port` 8443

#### Scenario: An old configuration file loads
- **WHEN** a node starts with a configuration file written before this change
- **THEN** it starts without a configuration migration, with an empty `wss_covered_ips` and no `https_port`

#### Scenario: A reader parses an old node
- **WHEN** a reader built after this change reads the `mixnet-websockets` response of a node built before it
- **THEN** it reads an empty `wss_covered_ips` and no `https_port`

### Requirement: nym-api serves the new fields on new routes and leaves the existing models unchanged

nym-api SHALL keep both fields in its described-node cache (`WebSocketsV3`) and SHALL serve `wss_covered_ips` to clients in `BasicEntryInformationV2` inside `SkimmedNodeV3`, on `/v4/unstable/nym-nodes/skimmed` and `/v4/unstable/nym-nodes/skimmed/entry-gateways`. `BasicEntryInformation`, `SkimmedNodeV1`, `SkimmedNodeV2`, `WebSocketsV1` and `WebSocketsV2`, and every existing route that serves them, MUST keep their current fields and field order, because released clients decode them with bincode.

#### Scenario: A released client still decodes the v2 route
- **WHEN** a client built before this change fetches `/v2/unstable/nym-nodes/skimmed/entry-gateways` with bincode from a nym-api built after it
- **THEN** the response decodes as before

#### Scenario: The v4 route carries the covered addresses
- **WHEN** a gateway announces `wss_covered_ips` and a client fetches `/v4/unstable/nym-nodes/skimmed/entry-gateways`
- **THEN** that gateway's entry information has the same `wss_covered_ips`

### Requirement: A client falls back to the v2 routes when the v4 routes are missing

The client's nym-api methods `get_basic_nodes_v4` and `get_basic_entry_assigned_nodes_v4` SHALL be used through wrappers that fall back to the v2 routes when the v4 request fails, and SHALL then treat every gateway as having no covered addresses.

#### Scenario: A new client against an old nym-api
- **WHEN** a client built after this change queries a nym-api that has no `/v4` routes
- **THEN** it reads the nodes from the v2 routes and connects as it does today
