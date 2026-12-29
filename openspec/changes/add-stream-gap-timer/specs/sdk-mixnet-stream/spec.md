# sdk-mixnet-stream Spec Delta

## MODIFIED Requirements

### Requirement: Opt-in gap timeout for loss-tolerant message streams

A stream SHALL deliver frames strictly in sequence order unless a gap timeout is set for it. While a gap timeout is set, when the oldest frame buffered behind a missing next sequence number has waited at least the timeout since it arrived, the router SHALL skip to the lowest buffered sequence number and SHALL deliver `StreamFailure::DataLoss` through the stream's ordered failure channel before the frames that follow, with the same delivery semantics as existing stream failures. After a skip the router SHALL apply the same rule to the next missing sequence number, so a burst of losses whose waiting frames are all older than the timeout is skipped in one pass. The check SHALL run when frames arrive and when the timeout runs out, so a skip does not depend on a later arrival. When the router's gap timer fires while messages are already queued for the router, the router SHALL handle up to 64 queued batches first and SHALL then skip the gaps that are still expired, even if more messages are queued. A gap that fills before the timeout SHALL cause no loss. A frame that arrives after its sequence number was skipped SHALL be dropped. The gap timeout SHALL be off by default; the overflow skip at `MAX_REORDER_BUFFER_BYTES` SHALL apply either way. The IP packet router stream (`IpMixStream`) SHALL set a gap timeout of 1.5 seconds.

#### Scenario: A lost frame no longer stalls the IPR tunnel

- **WHEN** a reply frame on an `IpMixStream` is lost and later frames keep arriving
- **THEN** once the missing frame has been missing for 1.5 seconds, the router skips it, `recv()` yields one `DataLoss`, and the buffered frames are delivered

#### Scenario: Byte streams keep strict ordering

- **WHEN** a frame is lost on a stream with no gap timeout and the buffer stays under the overflow cap
- **THEN** later frames stay buffered and nothing is delivered past the gap

#### Scenario: A gap that fills in time is not loss

- **WHEN** a missing frame arrives before the gap timeout
- **THEN** all frames are delivered in order with no `DataLoss`

#### Scenario: A burst of losses is skipped in one pass

- **WHEN** several frames in a row are lost and the frames buffered behind each gap have all waited at least the timeout
- **THEN** the router skips every expired gap in one pass, with one `DataLoss` per gap, and all buffered frames are delivered

#### Scenario: The last frame of a burst is not held

- **WHEN** a frame is lost, the frame after it is buffered, and no further frame arrives on the stream
- **THEN** when the buffered frame has waited for the timeout, the router skips the gap, and `recv()` yields one `DataLoss` and then the buffered frame

#### Scenario: A late frame already queued is delivered

- **WHEN** a single frame is missing and it is among the first 64 batches in the router's queue when the gap timer fires, with no other data frame of the same stream ahead of it
- **THEN** all frames are delivered in order with no `DataLoss`

#### Scenario: Traffic on other streams does not delay a skip

- **WHEN** the gap timer fires while a long queue of messages for other streams waits for the router
- **THEN** the router skips the gap after at most 64 more batches, not when the queue is empty
