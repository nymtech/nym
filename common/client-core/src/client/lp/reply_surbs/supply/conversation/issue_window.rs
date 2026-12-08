// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use std::time::{Duration, Instant};

/// The span the issue-rate cap counts over.
const WINDOW_LENGTH: Duration = Duration::from_secs(1);

/// What the level rule has ordered in the current window of the issue-rate cap.
pub(super) struct IssueWindow {
    start: Instant,

    /// SURBs ordered in the window.
    issued: usize,
}

impl IssueWindow {
    pub(super) fn new(now: Instant) -> Self {
        IssueWindow {
            start: now,
            issued: 0,
        }
    }

    pub(super) fn start_new_if_due(&mut self, now: Instant) {
        if now >= self.start + WINDOW_LENGTH {
            self.start = now;
            self.issued = 0;
        }
    }

    pub(super) fn has_room_for(&self, surbs: usize, issue_rate_cap: usize) -> bool {
        self.issued + surbs <= issue_rate_cap
    }

    pub(super) fn record(&mut self, surbs: usize) {
        self.issued += surbs;
    }
}
