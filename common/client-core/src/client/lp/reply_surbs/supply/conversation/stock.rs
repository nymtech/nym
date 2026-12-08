// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use crate::client::lp::reply_surbs::ReplySurbStatus;

/// What Alice counts Bob as holding for a conversation, and the stock she aims to keep there.
#[derive(Default)]
pub(super) struct Stock {
    /// Batches are numbered consecutively, so every number below this one has been issued.
    next_batch_number: u32,

    /// The SURBs Alice counts Bob as holding or about to receive.
    count: usize,

    /// The stock Alice aims to keep at Bob.
    level: usize,
}

impl Stock {
    /// Sets the count to what Bob reports holding plus what is still on its way to him and, when
    /// he asks for more, raises the level to it. Applied as it arrives, whether or not it is the
    /// newest.
    pub(super) fn apply_status(
        &mut self,
        status: ReplySurbStatus,
        batch_size: usize,
        ceiling: usize,
    ) {
        let available = status.available as usize;
        self.count = available + self.in_flight_surbs(status.batch_number, batch_size);
        if status.wanted > 0 {
            self.raise_level(available + status.wanted as usize, ceiling);
        }
    }

    /// SURBs in the batches numbered above `received`, the highest batch number Bob has received.
    fn in_flight_surbs(&self, received: u32, batch_size: usize) -> usize {
        let in_flight_batches = self
            .next_batch_number
            .saturating_sub(received)
            .saturating_sub(1);
        in_flight_batches as usize * batch_size
    }

    /// Raises the level to `asked`, up to the ceiling; never lowers it.
    pub(super) fn raise_level(&mut self, asked: usize, ceiling: usize) {
        self.level = self.level.max(asked.min(ceiling));
    }

    /// Sets the level to `level` whatever it was, which is how it comes down at an epoch change.
    pub(super) fn restart_level(&mut self, level: usize) {
        self.level = level;
    }

    pub(super) fn cap_count(&mut self, cap: usize) {
        self.count = self.count.min(cap);
    }

    pub(super) fn is_a_batch_below_level(&self, batch_size: usize) -> bool {
        self.count + batch_size <= self.level
    }

    pub(super) fn next_batch_number(&self) -> u32 {
        self.next_batch_number
    }

    /// Gives a new batch the next number and counts its SURBs as on their way to Bob.
    pub(super) fn order_batch(&mut self, batch_size: usize) {
        self.next_batch_number += 1;
        self.count += batch_size;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::lp::reply_surbs::test_helpers::{BATCH_SIZE, CEILING, status};

    #[test]
    fn a_status_counts_what_bob_holds_plus_the_batches_still_travelling() {
        let mut stock = Stock::default();
        for _ in 0..=10 {
            stock.order_batch(BATCH_SIZE);
        }

        // batch 7 was lost and 8 arrived, so 9 and 10 are still on their way
        stock.apply_status(status(20, 0, 8), BATCH_SIZE, CEILING);
        assert_eq!(20 + 2 * BATCH_SIZE, stock.count);

        // a number above any batch issued leaves nothing in flight
        stock.apply_status(status(20, 0, 50), BATCH_SIZE, CEILING);
        assert_eq!(20, stock.count);
    }

    #[test]
    fn a_status_asking_for_nothing_leaves_the_level_alone() {
        let mut stock = Stock::default();
        stock.apply_status(status(60, 30, 0), BATCH_SIZE, CEILING);
        assert_eq!(90, stock.level);

        // Bob holds more than the level, from silence pushes, and asks for nothing
        stock.apply_status(status(120, 0, 0), BATCH_SIZE, CEILING);
        assert_eq!(90, stock.level);
    }
}
