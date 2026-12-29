# Add Stream Gap Timer

## Why

The gap timeout (`add-stream-gap-timeout`, #7416) is checked only when a frame arrives on the stream. If the frame after a gap is the last of its burst, nothing arrives to run the check, and the buffered frame waits for the next arrival however long that takes. In a mainnet run of the merged code (10 `IpMixStream` tunnels of about 120 s), 25 gaps were skipped; at each skip the oldest buffered frame had waited past the 1.5 s timeout by a median of 1.2 s and at most 4.7 s.

## What Changes

- The router also wakes when the earliest gap timeout runs out and does the same skip then: `StreamFailure::DataLoss` in-band, then the buffered frames.
- If messages are already queued for the router at that moment, up to 64 batches of them are handled first, so a late frame waiting in the queue can still fill the gap, and traffic on other streams can't hold the skip off. As before, an arriving frame runs the check too, so a late frame queued behind another data frame of the same stream is still skipped.
- Streams without a gap timeout keep strict ordering, and the router sets no timer for them.
- Cost: a frame that is only late, not lost, now has the gap timeout to arrive. Before, it had until the next arrival after the timeout. So more late frames are dropped.

## Capabilities

### Modified Capabilities

- `sdk-mixnet-stream`: the gap timeout is also enforced when no further frame arrives.

## Impact

- `sdk/rust/nym-sdk/src/mixnet/stream/mod.rs`: the gap check moves from `send_to_stream` into `StreamEntry::skip_expired_gaps`; new `StreamMap::next_gap_deadline` and `StreamMap::skip_expired_gaps`; `run_router` gets one more `select!` branch. The router locks the stream map once more per loop to find the earliest deadline.
- No wire-protocol change and no public API change.
