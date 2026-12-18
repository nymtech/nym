// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use std::time::{Duration, Instant};

/// The single batches Alice pushes when Bob is silent, since a Bob with no SURBs cannot say so.
/// Unanswered data arms pushes until a reply; a reply arms a run that ends on its own. At most one
/// of the two is armed at a time.
#[derive(Default)]
pub(super) struct SilencePushes {
    armed: Option<ArmedPushes>,
}

struct ArmedPushes {
    next_push: Instant,

    /// The wait before `next_push`; it doubles after each push, up to the maximum.
    wait: Duration,

    /// Pushes left in a run once replies have stopped; `None` while data is unanswered, which
    /// pushes until a reply.
    pushes_left: Option<usize>,
}

impl SilencePushes {
    /// Arms pushes until a reply, counted from the first data no reply has followed: data sent
    /// while they are armed does not restart the wait.
    pub(super) fn record_data_sent(&mut self, now: Instant, first_wait: Duration) {
        if self.is_waiting_for_a_reply() {
            return;
        }
        self.armed = Some(ArmedPushes {
            next_push: now + first_wait,
            wait: first_wait,
            pushes_left: None,
        });
    }

    /// Arms a run of `run` pushes, should no reply follow this one.
    pub(super) fn record_reply(&mut self, now: Instant, first_wait: Duration, run: usize) {
        self.armed = Some(ArmedPushes {
            next_push: now + first_wait,
            wait: first_wait,
            pushes_left: Some(run),
        });
    }

    /// Whether a push is due now; it stays due until it is recorded as sent.
    pub(super) fn is_push_due(&self, now: Instant) -> bool {
        self.armed
            .as_ref()
            .is_some_and(|armed| now >= armed.next_push)
    }

    /// Records the due push as sent at `now`, which moves the schedule on: the wait doubles, up to
    /// `max_wait`, and a run has one push fewer left.
    pub(super) fn record_push(&mut self, now: Instant, max_wait: Duration) {
        let Some(armed) = self.armed.as_mut() else {
            return;
        };
        armed.wait = (armed.wait * 2).min(max_wait);
        armed.next_push = now + armed.wait;
        if let Some(pushes_left) = armed.pushes_left.as_mut() {
            *pushes_left -= 1;
            if *pushes_left == 0 {
                self.armed = None;
            }
        }
    }

    fn is_waiting_for_a_reply(&self) -> bool {
        self.armed
            .as_ref()
            .is_some_and(|armed| armed.pushes_left.is_none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST_WAIT: Duration = Duration::from_secs(10);
    const MAX_WAIT: Duration = Duration::from_secs(60);
    const RUN: usize = 5;

    #[test]
    fn unanswered_data_pushes_at_doubling_waits_from_the_first_data() {
        let start = Instant::now();
        let mut pushes = SilencePushes::default();
        pushes.record_data_sent(start, FIRST_WAIT);
        // later data with still no reply does not restart the wait
        pushes.record_data_sent(start + Duration::from_secs(5), FIRST_WAIT);

        assert_eq!(
            vec![10, 30, 70, 130, 190, 250],
            push_seconds(&mut pushes, start, 250)
        );
    }

    #[test]
    fn a_reply_arms_a_run_of_five_pushes_and_then_nothing() {
        let start = Instant::now();
        let mut pushes = SilencePushes::default();
        pushes.record_data_sent(start, FIRST_WAIT);
        // a reply ends the unanswered-data pushes and starts the run from itself
        pushes.record_reply(start + Duration::from_secs(5), FIRST_WAIT, RUN);

        assert_eq!(
            vec![15, 35, 75, 135, 195],
            push_seconds(&mut pushes, start, 600)
        );
    }

    #[test]
    fn data_after_a_reply_goes_back_to_pushing_until_a_reply() {
        let start = Instant::now();
        let mut pushes = SilencePushes::default();
        pushes.record_reply(start + Duration::from_secs(5), FIRST_WAIT, RUN);
        // the run gives way to pushes counted from this data, which do not stop after five
        pushes.record_data_sent(start + Duration::from_secs(6), FIRST_WAIT);

        assert_eq!(
            vec![16, 36, 76, 136, 196, 256],
            push_seconds(&mut pushes, start, 256)
        );
    }

    /// The seconds after `start`, up to `until`, at which a push falls due when the schedule is
    /// checked once a second and every due push is sent at once.
    fn push_seconds(pushes: &mut SilencePushes, start: Instant, until: u64) -> Vec<u64> {
        let mut seconds = Vec::new();
        for second in 0..=until {
            let now = start + Duration::from_secs(second);
            if pushes.is_push_due(now) {
                pushes.record_push(now, MAX_WAIT);
                seconds.push(second);
            }
        }
        seconds
    }
}
