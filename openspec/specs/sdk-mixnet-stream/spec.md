# sdk-mixnet-stream Specification

## Purpose
Stream-layer liveness for SDK mixnet streams: acknowledgement of accepted streams through the dialer's reply path, an opt-in establishment wait, passive liveness introspection, and automatic keepalive with in-band failure on streams whose peers have proven they speak the extension, all wire-compatible with peers that predate it.

## Requirements

### Requirement: NYM-REQ-00517 — Establishment acknowledgement
`MixnetListener::accept()` SHALL send an `OpenAck` frame to the dialer through the stream's anonymous reply path immediately after the inbound stream is registered. The ack SHALL be best-effort: a failed send is logged and the accepted stream is returned regardless.

#### Scenario: Listener acknowledges an accepted stream
- **WHEN** a remote `Open` is accepted and the stream registered
- **THEN** an `OpenAck` for that stream id is sent via the dialer's supplied SURBs

#### Scenario: Ack failure does not lose the stream
- **WHEN** the `OpenAck` send fails (for example, no reply SURBs available)
- **THEN** `accept()` still returns the usable stream and logs the failure

### Requirement: NYM-REQ-00518 — Opt-in establishment wait
`MixnetStream` SHALL provide `wait_established(timeout)`, resolving when the stream's `OpenAck`, or any subsequent frame from the peer, arrives. The caller supplies the timeout; the SDK SHALL NOT impose a default. `open_stream` SHALL NOT block on establishment. A timeout SHALL be reported as inconclusive (the peer may run an older SDK, be SURB-starved, or be unreachable) and SHALL leave the stream usable.

#### Scenario: Ack arrives
- **WHEN** the `OpenAck` for an outbound stream is received
- **THEN** pending and subsequent `wait_established` calls resolve successfully

#### Scenario: Peer data establishes when the ack was lost
- **WHEN** the `OpenAck` never arrives but a `Data` frame from the peer does
- **THEN** `wait_established` resolves, because data on the stream proves the peer accepted it

#### Scenario: Timeout is inconclusive
- **WHEN** `wait_established` times out
- **THEN** it returns a distinct timeout error and reads and writes on the stream continue to work

### Requirement: NYM-REQ-00519 — Wire compatibility for the establishment ack
`OpenAck` SHALL be carried in the existing `SphinxStream` LP frame layout with unchanged header size and field positions, such that a peer running code without this change rejects it during attribute parsing and drops it without error, stream disruption, or state creation. Decoding SHALL likewise reject unknown future discriminants cleanly.

#### Scenario: Unknown discriminant is dropped cleanly
- **WHEN** a frame whose msg-type discriminant is not recognised is received
- **THEN** it is dropped as a non-stream message with no effect on any stream

### Requirement: NYM-REQ-00520 — Passive liveness introspection
`MixnetStream` SHALL expose a getter reporting the time of the most recent inbound activity from the peer. Calling it SHALL generate no mixnet traffic.

#### Scenario: Getter reflects inbound frames
- **WHEN** any frame for the stream is received
- **THEN** a subsequent call to the getter reflects that activity

### Requirement: NYM-REQ-00521 — Liveness model documentation
The stream module documentation SHALL record why establishment acknowledgement is implemented at the stream layer: the SURB-ack layer forwards acknowledgements regardless of recipient state precisely so delivery acks cannot become an online-status oracle, so acknowledgement requires the recipient's active consent by responding. The documentation SHALL state that the acknowledgement consumes one of the reply SURBs the dialer already attaches to the `Open`.

#### Scenario: Architecture documentation explains the layer choice
- **WHEN** a developer reads the stream `ARCHITECTURE.md`
- **THEN** it explains the gateway's unconditional ack forwarding, the oracle risk of a conditional ack, and the consent-based stream-layer design, with a reference to the gateway's final-hop handling

### Requirement: NYM-REQ-00522 — Automatic keepalive pings armed idle streams only
The stream router SHALL send a `Ping` (nonce in the sequence-number field, empty payload) on an armed outbound stream that has received no inbound frame for the fixed ping interval (`DEFAULT_PING_INTERVAL`, 60 seconds). An unarmed stream SHALL NOT be pinged, and a stream with inbound activity within the interval SHALL NOT be pinged. Any received frame for a stream SHALL reset its liveness clock and refresh its idle-reaper activity. Liveness frames SHALL be sent without blocking the router: a frame that does not fit the input channel is deferred to the next sweep and SHALL NOT count as a miss. The nonce SHALL stay fixed while a ping is unanswered, so a pong slower than one interval still matches.

#### Scenario: Idle armed stream is pinged
- **WHEN** an armed outbound stream receives nothing for a full ping interval
- **THEN** the router sends one `Ping` with a fresh nonce

#### Scenario: Active stream generates no keepalive traffic
- **WHEN** data frames keep arriving on a stream
- **THEN** no `Ping` is sent for it

#### Scenario: Congested input channel defers rather than stalls
- **WHEN** the shared input channel is full at sweep time
- **THEN** the ping is skipped without counting a miss and the router keeps demultiplexing; the send is retried next sweep

#### Scenario: Unarmed stream is never pinged
- **WHEN** a stream's peer has never sent an `OpenAck`, `Ping`, or `Pong` (for example a stream to an IP packet router)
- **THEN** the stream never arms and no `Ping` is ever sent on it

### Requirement: NYM-REQ-00523 — Pong attests stream registration
The router SHALL answer a received `Ping` with a `Pong` echoing the nonce, if and only if the stream id is currently registered. Pings for unknown stream ids SHALL be dropped silently and SHALL NOT occupy orphan-buffer slots.

#### Scenario: Registered stream pongs
- **WHEN** a `Ping` arrives for a registered stream
- **THEN** a `Pong` with the same nonce is sent via the stream's reply path

#### Scenario: Removed stream is silent
- **WHEN** a `Ping` arrives for a stream id not in the table
- **THEN** no response is sent and no state is created

### Requirement: NYM-REQ-00524 — Unresponsive peers fail the stream in-band
On a stream where liveness enforcement is armed, after a fixed threshold (`DEFAULT_MISSED_PONGS_THRESHOLD`, 3) of consecutive unanswered pings, the router SHALL deliver `StreamFailure::PeerUnresponsive` through the stream's ordered failure channel, with the same delivery semantics as existing stream failures: `recv()` yields it once in order, `AsyncRead` fails the stream.

#### Scenario: Missed pongs fail an armed stream
- **WHEN** the threshold of consecutive pings on an armed stream elicit no `Pong` and no other inbound frame
- **THEN** the consumer observes `PeerUnresponsive` in-band, after any data received before the failure

#### Scenario: Any inbound frame resets the count
- **WHEN** a data frame arrives after two unanswered pings
- **THEN** the missed-pong count resets and no failure is delivered

#### Scenario: Armed stream regains keepalive after life returns
- **WHEN** an armed stream tripped the miss threshold and any frame from the peer later arrives
- **THEN** keepalive pinging resumes, so a later real death is detected at ping cadence rather than by the idle reaper

### Requirement: NYM-REQ-00525 — Liveness enforcement arms only on proof of the extension
A stream SHALL arm liveness enforcement only after receiving an `OpenAck`, `Pong`, or `Ping` from its peer. An unarmed stream SHALL never be pinged and SHALL never fail, so a peer running an older SDK, or a peer that speaks a different protocol, never causes a spurious failure. Gating pings on arming confines keepalive to peers that have proven they speak the extension.

#### Scenario: Old peers never cause failure
- **WHEN** an outbound stream's peer never sends any liveness frame
- **THEN** the stream never arms, is never pinged, and never receives `PeerUnresponsive`

#### Scenario: First pong arms enforcement
- **WHEN** a stream that has never been armed receives a `Pong`
- **THEN** subsequent missed-pong runs reaching the threshold fail the stream in-band

### Requirement: NYM-REQ-00526 — Wire compatibility for keepalive frames
`Ping` and `Pong` SHALL be carried in the existing `SphinxStream` LP frame layout with unchanged header size and field positions, such that a peer running code without this change rejects them during attribute parsing and drops them without error, stream disruption, or state creation.

#### Scenario: Unknown keepalive discriminant is dropped cleanly
- **WHEN** a frame whose msg-type discriminant is not recognised is received
- **THEN** it is dropped as a non-stream message with no effect on any stream

### Requirement: NYM-REQ-00527 — Keepalive SURB allocation
The stream path SHALL attach a count of reply SURBs to `Ping` frames that exceeds the single SURB its `Pong` consumes, while keeping the ping a single Sphinx packet. `DEFAULT_NUMBER_OF_SURBS` and non-stream send paths SHALL be unchanged.

#### Scenario: Keepalive does not deplete the SURB pool
- **WHEN** an idle armed stream completes a ping/pong exchange
- **THEN** the dialer-funded SURB pool at the acceptor does not shrink

### Requirement: NYM-REQ-00528 — Fixed keepalive timing
The ping interval and the missed-pong threshold SHALL be fixed module constants (`DEFAULT_PING_INTERVAL` 60 seconds, `DEFAULT_MISSED_PONGS_THRESHOLD` 3), with no client override. A consumer that needs different timing wraps the stream with its own liveness policy.

#### Scenario: Timing comes from the constants
- **WHEN** the router pings an armed stream and counts missed pongs
- **THEN** it uses the fixed `DEFAULT_PING_INTERVAL` and `DEFAULT_MISSED_PONGS_THRESHOLD` values

### Requirement: NYM-REQ-00635 — Opt-in gap timeout for loss-tolerant message streams

A stream SHALL deliver frames strictly in sequence order unless a gap timeout is set for it. While a gap timeout is set, when the oldest frame buffered behind a missing next sequence number has waited at least the timeout since it arrived, the router SHALL skip to the lowest buffered sequence number and SHALL deliver `StreamFailure::DataLoss` through the stream's ordered failure channel before the frames that follow, with the same delivery semantics as existing stream failures. After a skip the router SHALL apply the same rule to the next missing sequence number, so a burst of losses whose waiting frames are all older than the timeout is skipped in one pass. The check SHALL run when frames arrive. A gap that fills before the timeout SHALL cause no loss. A frame that arrives after its sequence number was skipped SHALL be dropped. The gap timeout SHALL be off by default; the overflow skip at `MAX_REORDER_BUFFER_BYTES` SHALL apply either way. The IP packet router stream (`IpMixStream`) SHALL set a gap timeout of 1.5 seconds.

#### Scenario: A lost frame no longer stalls the IPR tunnel

- **WHEN** a reply frame on an `IpMixStream` is lost and later frames keep arriving
- **THEN** once the missing frame has been missing for 1.5 seconds, the next arriving frame triggers a skip, `recv()` yields one `DataLoss`, and the buffered frames are delivered

#### Scenario: Byte streams keep strict ordering

- **WHEN** a frame is lost on a stream with no gap timeout and the buffer stays under the overflow cap
- **THEN** later frames stay buffered and nothing is delivered past the gap

#### Scenario: A gap that fills in time is not loss

- **WHEN** a missing frame arrives before the gap timeout
- **THEN** all frames are delivered in order with no `DataLoss`

#### Scenario: A burst of losses is skipped in one pass

- **WHEN** several frames in a row are lost and the frames buffered behind each gap have all waited at least the timeout
- **THEN** the next arriving frame triggers a skip past every expired gap, with one `DataLoss` per gap, and all buffered frames are delivered
