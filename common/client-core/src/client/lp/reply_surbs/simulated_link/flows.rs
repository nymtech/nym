// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::client::lp::reply_surbs::test_helpers::{
    BATCH_SIZE, CEILING, LOW_THRESHOLD, OPENER, recipient, store_with_byte_cap,
};

/// One way across the link in the flows that need an exact timeline.
const ONE_WAY: Duration = Duration::from_secs(1);

const ROUND_TRIP: Duration = Duration::from_secs(2);

// flows without loss

#[test]
fn a_backlog_raises_the_level_to_the_ceiling_once_packets_wait() {
    let mut harness = Harness::new(1);
    harness.fix_delay(ONE_WAY);
    harness.send_request(recipient(1), QUEUE_BOUND);
    harness.step();
    assert_eq!(OPENER, harness.sender.surbs_ordered);

    // the request and the opener land together: the opener's SURBs are taken at once, with
    // nothing waiting behind them yet, so their statuses ask only for the low threshold
    harness.run_for(Duration::from_millis(2500));
    assert_eq!(OPENER, harness.sender.replies_recovered);

    // the threshold's SURBs release as many waiting packets, whose statuses count the rest of
    // the backlog and raise the level to the ceiling
    harness.run_for(ROUND_TRIP);
    assert_eq!(OPENER + LOW_THRESHOLD, harness.sender.replies_recovered);

    // so the rest of the backlog follows a round trip later
    harness.run_for(ROUND_TRIP);
    assert_eq!(QUEUE_BOUND, harness.sender.replies_recovered);

    // what was ordered is what the replies used and a full stock at the ceiling, nothing more
    harness.run_for(ROUND_TRIP);
    assert_eq!(QUEUE_BOUND + CEILING, harness.sender.surbs_ordered);
    assert_eq!(0, harness.sender.replies_unknown);
}

#[test]
fn a_light_stream_settles_at_the_low_threshold_and_never_waits() {
    let mut harness = Harness::new(1);
    harness.fix_delay(ONE_WAY);
    let requests: usize = 120;
    for interval in 0..requests {
        harness.send_request(recipient(1), 1);
        harness.run_for(Duration::from_millis(500));
        // every reply arrives one round trip after its request, so the last four are on their way
        assert_eq!(
            interval.saturating_sub(3),
            harness.sender.replies_recovered,
            "after request {interval}"
        );
    }

    harness.run_for(ROUND_TRIP);
    assert_eq!(requests, harness.sender.replies_recovered);
    // the first status asks for the low threshold, so the stock settles there, not at the opener
    let stock = harness.sender.surbs_ordered - requests;
    assert!(
        stock > LOW_THRESHOLD - BATCH_SIZE && stock <= LOW_THRESHOLD,
        "stock of {stock}"
    );
}

#[test]
fn a_full_holding_queue_does_not_slow_the_replies() {
    let mut harness = Harness::new(1);
    harness.fix_delay(ONE_WAY);
    let tag = harness.send_request(recipient(1), 0);
    // 300 packets a second, more than a ceiling per round trip carries, so the queue stays full
    harness.stream(tag, 30, Duration::from_secs(10));

    // the status is written at the take, so a full queue still gets a ceiling per round trip
    let ceiling_per_10_s = CEILING * 5;
    for _ in 0..3 {
        let replies = harness.stream(tag, 30, 5 * ROUND_TRIP);
        assert_eq!(ceiling_per_10_s, replies);
    }
}

// flows under loss and reordering

#[test]
fn a_download_at_22_percent_loss_keeps_the_expected_fraction_of_the_lossless_rate() {
    let lossless = download(0.0);
    let lossy = download(0.22);

    // a reply needs its batch and itself to cross, each surviving 78% of the time; loss must not
    // cost much more than that
    let fraction = lossy as f64 / lossless as f64;
    let expected = 0.78 * 0.78;
    assert!(fraction > expected - 0.1, "fraction of {fraction}");
}

#[test]
fn a_lost_batch_is_replaced_and_costs_no_reply() {
    let baseline = trickle(TargetedLoss::Nothing);
    let lost_batch = trickle(TargetedLoss::NextBatch);

    // the next batch to arrive shows the lost one gone and the count drops by it
    assert_eq!(baseline.replies, lost_batch.replies);
    assert_eq!(baseline.ordered + BATCH_SIZE, lost_batch.ordered);
}

#[test]
fn a_lost_status_loses_its_reply_and_nothing_else() {
    let baseline = trickle(TargetedLoss::Nothing);
    let lost_status = trickle(TargetedLoss::NextReply);

    // the next status says all the lost one did
    assert_eq!(baseline.replies - 1, lost_status.replies);
    assert_eq!(baseline.ordered, lost_status.ordered);
}

#[test]
fn batches_overtaking_each_other_in_a_ramp_re_issue_at_most_a_ceiling() {
    // the default delay spreads a ramp's batches over a second, so later ones overtake earlier
    // ones and statuses write off batches still on their way
    let mut harness = Harness::new(1);
    harness.send_request(recipient(1), QUEUE_BOUND);
    harness.run_for(Duration::from_secs(10));
    assert_eq!(QUEUE_BOUND, harness.sender.replies_recovered);

    // on an exact timeline the same backlog orders its replies and one stock at the ceiling
    let exact = QUEUE_BOUND + CEILING;
    assert!(
        harness.sender.surbs_ordered <= exact + CEILING,
        "ordered {}",
        harness.sender.surbs_ordered
    );
}

// flows across time

#[test]
fn a_stream_keeps_going_across_an_epoch_change() {
    let mut harness = Harness::new(1);
    harness.fix_delay(ONE_WAY);
    let tag = harness.send_request(recipient(1), 0);
    // 50 packets a second; the sender sees the new epoch a minute in, the receiver two minutes
    // later, and the flow runs past the end of the old epoch's SURBs on both sides
    let per_10_s = 50 * 10;
    let mut written = 0;
    for second in (0..15 * 60).step_by(10) {
        if second == 60 {
            harness.sender.epoch = KNOWN_EPOCH + 1;
        }
        if second == 180 {
            harness.receiver.epoch = KNOWN_EPOCH + 1;
        }
        let replies = harness.stream(tag, 5, Duration::from_secs(10));
        written += per_10_s;

        // past the first round trip, the restarted level costs at most a batch's worth of delay
        if second > 0 {
            assert!(
                replies.abs_diff(per_10_s) <= BATCH_SIZE,
                "{replies} at {second} s"
            );
        }
    }
    harness.run_for(ROUND_TRIP);

    // nothing waited past the queue's bound or hold limit, and no reply came on a SURB the sender
    // had already forgotten
    assert_eq!(written, harness.sender.replies_recovered);
    assert_eq!(0, harness.sender.replies_unknown);
}

#[test]
fn a_restarted_receiver_is_resupplied_by_a_silence_push() {
    let mut harness = Harness::new(1);
    harness.fix_delay(ONE_WAY);
    harness.send_request(recipient(1), BATCH_SIZE);
    harness.run_for(Duration::from_secs(5));
    assert_eq!(BATCH_SIZE, harness.sender.replies_recovered);

    harness.receiver = Receiver::new(harness.now);
    harness.send_request(recipient(1), BATCH_SIZE);
    // the sender still counts the receiver as stocked, so the reply waits for the silence push 10 s
    // after the unanswered request, and goes a round trip after it
    harness.run_for(Duration::from_millis(11500));
    assert_eq!(BATCH_SIZE, harness.sender.replies_recovered);
    harness.run_for(Duration::from_secs(1));
    assert_eq!(2 * BATCH_SIZE, harness.sender.replies_recovered);
}

#[test]
fn an_evicted_conversation_is_resupplied_by_a_silence_push() {
    let mut harness = Harness::new(1);
    harness.fix_delay(ONE_WAY);
    harness.receiver.store = store_with_byte_cap(CEILING * LpReplySurb::SIZE, harness.now);
    harness.send_request(recipient(1), BATCH_SIZE);
    harness.run_for(Duration::from_secs(20));

    // a second conversation ramps to the ceiling, which evicts the quiet one, and gets its whole
    // backlog
    harness.send_request(recipient(2), QUEUE_BOUND);
    assert_eq!(QUEUE_BOUND, harness.replies_during(Duration::from_secs(10)));

    // the evicted conversation's reply waits for the silence push 10 s after its request
    harness.send_request(recipient(1), BATCH_SIZE);
    assert_eq!(0, harness.replies_during(Duration::from_secs(12)));
    assert_eq!(BATCH_SIZE, harness.replies_during(Duration::from_secs(1)));
}

#[test]
fn a_short_outage_ends_with_a_silence_push_and_a_long_one_with_the_next_data() {
    let ten_seconds = Duration::from_secs(10);
    let per_10_s = 10 * 10;

    // a minute: the run of pushes started by the last reply is still going, and its push 70 s
    // after that reply gets through
    let (mut harness, tag) = outage(Duration::from_secs(60));
    assert_eq!(0, harness.stream(tag, 1, ten_seconds));
    assert!(harness.stream(tag, 1, ten_seconds) > 0);
    assert_eq!(per_10_s, harness.stream(tag, 1, ten_seconds));

    // longer than the run: nothing until the sender writes again, whose push follows 10 s later
    let (mut harness, tag) = outage(Duration::from_secs(200));
    assert_eq!(0, harness.stream(tag, 1, Duration::from_secs(5 * 60)));
    harness.send_request(recipient(1), 0);
    assert_eq!(0, harness.stream(tag, 1, Duration::from_secs(11)));
    assert!(harness.stream(tag, 1, ten_seconds) > 0);
    assert_eq!(per_10_s, harness.stream(tag, 1, ten_seconds));
}

#[test]
fn an_idle_conversation_comes_back_when_the_receiver_writes() {
    let mut harness = Harness::new(1);
    harness.fix_delay(ONE_WAY);
    let tag = harness.send_request(recipient(1), BATCH_SIZE);
    // past the run of silence pushes, then past the idle timeout
    harness.run_for(Duration::from_secs(5 * 60));
    let ordered = harness.sender.surbs_ordered;
    harness.run_for(Duration::from_secs(60 * 60));
    assert_eq!(ordered, harness.sender.surbs_ordered);

    // the receiver still holds live SURBs, and a reply recovered on one makes the conversation
    // active again, so the sender refills what it used
    let written = 10 * BATCH_SIZE;
    harness.receiver.write(tag, written);
    harness.run_for(ROUND_TRIP + ONE_WAY);
    assert_eq!(BATCH_SIZE + written, harness.sender.replies_recovered);
    assert!(harness.sender.surbs_ordered > ordered);
}

#[test]
fn a_close_drops_the_replies_still_arriving_until_the_next_data() {
    let mut harness = Harness::new(1);
    harness.fix_delay(ONE_WAY);
    harness.send_request(recipient(1), QUEUE_BOUND);
    // closed once the level is at the ceiling and the rest of the backlog is on its way, as in the
    // ramp flow
    harness.run_for(Duration::from_millis(4500));
    harness.sender.supply.close_conversation(recipient(1));
    let ordered = harness.sender.surbs_ordered;
    let recovered = harness.sender.replies_recovered;
    assert_eq!(OPENER + LOW_THRESHOLD, recovered);

    // the rest of the backlog arrives and is dropped unsealed, and nothing more is ordered
    harness.run_for(Duration::from_secs(20));
    assert_eq!(recovered, harness.sender.replies_recovered);
    assert_eq!(
        QUEUE_BOUND - recovered,
        harness.sender.replies_dropped_closed
    );
    assert_eq!(ordered, harness.sender.surbs_ordered);

    // the next data reopens it: its reply goes on a SURB the receiver still holds
    harness.send_request(recipient(1), BATCH_SIZE);
    harness.run_for(ROUND_TRIP + ONE_WAY);
    assert_eq!(recovered + BATCH_SIZE, harness.sender.replies_recovered);
    assert!(harness.sender.surbs_ordered > ordered);
}

// a receiver who lies in its status

#[test]
fn a_receiver_claiming_an_empty_stock_is_held_to_one_ceiling_a_second() {
    let mut harness = Harness::new(1);
    harness.receiver.lies = true;
    // writing as fast as it can, so every SURB it gets carries a lie straight back
    let tag = harness.send_request(recipient(1), 0);
    harness.stream(tag, 30, Duration::from_secs(10));

    // every status claims nothing held and nothing on its way, so the sender would refill a ceiling
    // per reply; the issue-rate cap holds it to exactly one a second (the default delay spreads the
    // replies, so statuses arrive in every window)
    for _ in 0..3 {
        let ordered = harness.sender.surbs_ordered;
        harness.stream(tag, 30, Duration::from_secs(10));
        assert_eq!(10 * CEILING, harness.sender.surbs_ordered - ordered);
    }
}

/// Which single item a trickle loses.
enum TargetedLoss {
    Nothing,
    NextBatch,
    NextReply,
}

/// What a trickle ends with.
struct Outcome {
    replies: usize,
    ordered: usize,
}

/// A reply packet every 500 ms for a minute on an exact timeline, losing `loss` 20 s in.
fn trickle(loss: TargetedLoss) -> Outcome {
    let mut harness = Harness::new(1);
    harness.fix_delay(ONE_WAY);
    let tag = harness.send_request(recipient(1), 1);
    for interval in 0..120 {
        if interval == 40 {
            match loss {
                TargetedLoss::Nothing => {}
                TargetedLoss::NextBatch => harness.to_receiver.lose_next = 1,
                TargetedLoss::NextReply => harness.to_sender.lose_next = 1,
            }
        }
        harness.receiver.write(tag, 1);
        harness.run_for(Duration::from_millis(500));
    }
    harness.run_for(ROUND_TRIP + ONE_WAY);
    Outcome {
        replies: harness.sender.replies_recovered,
        ordered: harness.sender.surbs_ordered,
    }
}

/// A download at 300 packets a second over the default delay, losing `loss` of what crosses
/// either way: the replies recovered in a minute once it has run for 20 s.
fn download(loss: f64) -> usize {
    let mut harness = Harness::new(1);
    harness.set_loss(loss);
    let tag = harness.send_request(recipient(1), 0);
    harness.stream(tag, 30, Duration::from_secs(20));
    harness.stream(tag, 30, Duration::from_secs(60))
}

/// A stream where only the receiver sends, 10 packets a second for 30 s, then both links down for
/// `outage`, writing all along.
fn outage(outage: Duration) -> (Harness, AnonymousSenderTag) {
    let mut harness = Harness::new(1);
    harness.fix_delay(ONE_WAY);
    let tag = harness.send_request(recipient(1), 0);
    harness.stream(tag, 1, Duration::from_secs(30));
    harness.set_loss(1.0);
    harness.stream(tag, 1, outage);
    harness.set_loss(0.0);
    (harness, tag)
}
