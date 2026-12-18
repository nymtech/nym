// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use std::time::{Duration, Instant};

/// When either side last used the conversation, and whether Alice closed it.
#[derive(Default)]
pub(super) struct Activity {
    /// When Alice last sent data or a reply was last recovered; `None` until her first data.
    last_used: Option<Instant>,

    /// Set by an explicit close, until Alice next sends data.
    closed: bool,
}

impl Activity {
    /// Records data Alice sent, which also reopens a closed conversation.
    pub(super) fn record_data_sent(&mut self, now: Instant) {
        self.last_used = Some(now);
        self.closed = false;
    }

    pub(super) fn record_reply(&mut self, now: Instant) {
        self.last_used = Some(now);
    }

    pub(super) fn close(&mut self) {
        self.closed = true;
    }

    pub(super) fn is_closed(&self) -> bool {
        self.closed
    }

    /// Whether the conversation is open and either side used it within the idle timeout.
    pub(super) fn is_active(&self, now: Instant, idle_timeout: Duration) -> bool {
        !self.closed
            && self
                .last_used
                .is_some_and(|last_used| now < last_used + idle_timeout)
    }
}
