# Tasks: Add Stream Gap Timer

## 1. Stream router

- [x] 1.1 Move the gap check from `send_to_stream` into `StreamEntry::skip_expired_gaps`, unchanged
- [x] 1.2 Add `StreamMap::next_gap_deadline` (earliest over all streams, `None` if no gap is timed) and `StreamMap::skip_expired_gaps`
- [x] 1.3 In `run_router`, wake at that deadline; handle up to 64 queued batches first, then skip the gaps that are still expired

## 2. Tests

- [x] 2.1 The last frame of a burst is released by the timeout, with no later arrival
- [x] 2.2 A late frame already queued when the timer is due is delivered, not skipped
- [x] 2.3 A stream without a gap timeout keeps waiting while the timer runs for another stream
- [x] 2.4 With two timed streams, each gap is skipped at its own timeout, counted from the oldest waiting frame
- [x] 2.5 A backlog for another stream does not hold off an overdue gap
