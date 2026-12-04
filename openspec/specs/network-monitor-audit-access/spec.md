# network-monitor-audit-access Specification

## Purpose
How a network monitor run by any party can be read for audit without its operator token: the audit keys' path from the network-monitors contract to each orchestrator, the audit token (an Ed25519 JWT signed by an audit key and naming one orchestrator as its audience) and the rules for issuing and verifying it with `nym-jwt`, the shared bearer layer of `nym-http-api-common` accepting it beside a static token, and which orchestrator routes it opens.
## Requirements
### Requirement: Every orchestrator takes the audit keys from the network monitors contract

The orchestrator SHALL read the set of audit keys with the contract's `AuditKeys {}` query at start-up, before it serves, and SHALL read it again every `audit_key_refresh_interval` (default 10 minutes), holding the latest answer in memory. A start-up read that fails MUST abort start-up, which is also what stops an orchestrator from running against a contract that predates the query. A later read that fails MUST leave the held set as it was. While the contract holds no key, the orchestrator holds none, and every audit token MUST be refused while the operator token keeps working.

The keys are never a launch argument or a file. Taking them from the contract means the admin grants or withdraws a holder's access at every orchestrator with one transaction, and an operator cannot add a key of their own. A change to the set reaches an orchestrator at its next refresh, so for up to one refresh interval an orchestrator may still accept tokens signed by a removed key and refuse those signed by an added one. From that refresh on, every token signed by a removed key is refused, which makes removing a key the way to revoke every token issued with it, and leaves the tokens of every other key untouched.

#### Scenario: An added key takes effect within one refresh interval
- **WHEN** the admin adds an audit key to the contract
- **THEN** within one `audit_key_refresh_interval` the orchestrator accepts tokens signed by it

#### Scenario: A removed key stops working within one refresh interval
- **WHEN** the admin removes an audit key from the contract
- **THEN** within one `audit_key_refresh_interval` the orchestrator refuses tokens signed by it, and keeps accepting tokens signed by every other key in the set

#### Scenario: A failed refresh keeps the keys already held
- **WHEN** a periodic read of the audit keys fails
- **THEN** the orchestrator keeps verifying audit tokens against the keys it last read, and reads again at the next interval

#### Scenario: No key set means no audit access
- **WHEN** the contract holds no audit key
- **THEN** the orchestrator refuses every audit token and serves the operator token as before

#### Scenario: A contract without the query stops start-up
- **WHEN** the orchestrator starts against a network monitors contract that does not know `AuditKeys {}`
- **THEN** start-up aborts with an error naming the query, and no HTTP server or background task begins

### Requirement: An audit token is an Ed25519 JWT naming its audience and its expiry

An audit token SHALL be a compact JWT signed with EdDSA over Ed25519 by an audit key, carrying an `aud` claim equal to the base58 ed25519 identity key the target orchestrator announces on chain, and an `exp` claim. It SHALL be presented as `Authorization: Bearer <token>`. The `nym-jwt` crate SHALL provide exactly the two operations on such a token: issuing one from a signing key, an audience and a lifetime, and verifying one against a verification key and an expected audience.

Verification MUST check the signature against the key its caller supplies and MUST NOT use a key carried in the token, whatever the token's header or claims say. It MUST accept EdDSA only, MUST refuse a token whose audience is absent or differs from the expected one, and MUST refuse a token past its expiry. It MUST NOT refuse a token because its issue time or its not-before time lies ahead of the verifier's clock: a holder and an orchestrator do not share a clock, and expiry is the only time bound an audit token has. A token dated to start later is therefore accepted early. The orchestrator MUST NOT bound how far ahead an expiry lies: each audit key's holder decides the lifetime of the tokens it issues.

The audience ties a token to one orchestrator, so a token captured at one operator's proxy opens nothing at another's. A captured token can still be replayed at the orchestrator it names until it expires, which is why lifetimes are expected to be short and why an audit key can be removed. A key carried in the token is never trusted because a verifier that did so would accept a token signed by anyone.

#### Scenario: A token issued for an orchestrator verifies there
- **WHEN** a token is issued with an audit key for an orchestrator's identity key and presented to that orchestrator before its expiry
- **THEN** verification succeeds

#### Scenario: A token issued by a clock ahead of the orchestrator's verifies
- **WHEN** a token whose issue time and not-before time lie ahead of the orchestrator's clock is presented to it before its expiry
- **THEN** verification succeeds

#### Scenario: A token for another orchestrator is refused
- **WHEN** a token whose `aud` names one orchestrator's identity key is presented to a different orchestrator
- **THEN** verification fails, although the signature is an audit key's

#### Scenario: An expired token is refused
- **WHEN** a token is presented after the time in its `exp` claim
- **THEN** verification fails

#### Scenario: A key carried in the token is ignored
- **WHEN** a token is signed by a key that is not an audit key and carries that key in its header
- **THEN** verification fails, because the signature is checked only against the key the verifier was given

#### Scenario: A token without an audience is refused
- **WHEN** a token signed by an audit key carries no `aud` claim
- **THEN** verification fails

### Requirement: The shared bearer layer accepts an audit token beside its static token when configured to

The bearer authentication layer of `nym-http-api-common` SHALL keep accepting a request that presents its static token, compared in constant time, as it does today. It SHALL additionally offer a mode, compiled only under a `jwt` feature and enabled per layer by naming a handle to the verification keys and the expected audience, in which a request whose bearer value is not the static token is accepted when that value verifies as an audit token against any key the handle currently holds. While the handle holds no key the token MUST be refused. A layer built without that mode MUST accept only its static token, and a crate that does not enable the feature MUST compile none of it.

The layer MUST refuse an empty bearer value, whatever it was built with, including a layer whose static token is empty.

The layer MUST NOT write the presented header value or the parsed token to any log, at any level.

The check has to live in the one layer rather than in a second layer beside it, because stacked layers each have to pass, and the requirement is that either credential suffices. An empty static token used to let in a request presenting an empty bearer value, which left the routes behind it open to anyone; some of the layer's users do not refuse an empty token at start-up.

#### Scenario: The static token is still accepted
- **WHEN** a request presents the layer's static token to a layer with the audit mode enabled
- **THEN** the request is accepted without any token verification

#### Scenario: A valid audit token is accepted
- **WHEN** a request presents an audit token that verifies against one of the held keys and the expected audience
- **THEN** the request is accepted

#### Scenario: An audit token is refused while no key is held
- **WHEN** a request presents an audit token and the handle holds no key
- **THEN** the request is refused, and a request presenting the static token is still accepted

#### Scenario: A layer without the mode accepts only its static token
- **WHEN** a request presents a well-formed audit token to a layer built with the static token alone
- **THEN** the request is refused

#### Scenario: An empty bearer value is refused
- **WHEN** a request presents `Authorization: Bearer` with an empty value to a layer whose static token is empty
- **THEN** the request is refused

#### Scenario: A presented secret is not logged
- **WHEN** a request presents a wrong token and debug logging is on
- **THEN** no log line carries the header value or the token

### Requirement: An audit token opens the orchestrator's results and aggregates and nothing else

The orchestrator SHALL accept either its operator token (`metrics_and_results_token`) or an audit token on every route under `/v1/results` and `/v1/aggregates`. It MUST accept only the operator token on `/v1/metrics/prometheus`, and only the `agents_token` on the agent routes. The audience it expects of an audit token MUST be its own ed25519 identity key, the one it reconciles on chain at start-up.

Results and aggregates are the routes that read the database, and the tokens in front of them exist to keep anyone from loading an orchestrator with such reads, not to keep their contents secret. The audit token gives each audit key's holder those reads on every orchestrator, for checking a monitor against its evidence and for aggregating several monitors' data. Prometheus stays the operator's own. The agent routes stay closed to it because announcing an agent spends the orchestrator's funds on a transaction.

#### Scenario: An audit token reads results and aggregates
- **WHEN** a request presents a valid audit token to a route under `/v1/results` or `/v1/aggregates`
- **THEN** it is served as it would be for the operator token

#### Scenario: An audit token does not open Prometheus
- **WHEN** a request presents a valid audit token to `/v1/metrics/prometheus`
- **THEN** the request is refused

#### Scenario: An audit token does not open the agent routes
- **WHEN** a request presents a valid audit token to `/v1/agent/announce`
- **THEN** the request is refused and no transaction is sent
