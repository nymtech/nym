# node-status-api-monitoring Spec Delta

## MODIFIED Requirements

### Requirement: Candidate contact URLs SHALL be derived from declared IPs, with a custom bond port overriding all fallbacks

For a node with no custom HTTP API port in its bond, the candidate list MUST be, per declared IP: `http://{ip}:8080`, `http://{ip}:8000`, `https://{ip}:8443`, `https://{ip}`, `http://{ip}`. The `:8443` candidate comes before `https://{ip}` because every node serves its node HTTPS site on 8443 (`add-gateway-pq-tls`), and the scraper reads a nym-api model that does not carry the announced HTTPS port. `https://{ip}` on 443 stays for nodes that have not moved yet. The port 8443 SHALL come from a constant next to `DEFAULT_NYM_NODE_HTTP_PORT` whose name does not say WireGuard. An IPv6 address MUST be written in brackets in every candidate, for example `http://[2001:db8::1]:8080`. When the bond declares a custom HTTP API port, the candidate list MUST be replaced by exactly `http://{ip}:{custom_port}` per declared IP with **no** fallback to the default ports, so a wrong custom port makes both scrapers fail for that node by design (it disambiguates multiple nodes sharing one IP).

#### Scenario: Custom port suppresses fallbacks
- **GIVEN** a node whose bond declares a custom HTTP API port that is closed
- **WHEN** either scraper tries to reach it
- **THEN** only the custom-port URL is attempted and the node is skipped for that cycle

#### Scenario: HTTPS on 8443 is tried before 443
- **GIVEN** a node with declared IP `1.1.1.1` and no custom HTTP API port
- **WHEN** the candidate list is built
- **THEN** it contains `https://1.1.1.1:8443` followed directly by `https://1.1.1.1`

#### Scenario: An IPv6 host is bracketed
- **GIVEN** a node with declared IP `2001:db8::1` and no custom HTTP API port
- **WHEN** the candidate list is built
- **THEN** it contains `http://[2001:db8::1]:8080` and `https://[2001:db8::1]:8443`
