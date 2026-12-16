// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! A queue with priorities: one bounded queue per [`Priority`], read highest first.
//!
//! What lets a worker pool take urgent jobs ahead of the rest, queued before them or not, while each
//! kind keeps a bound of its own, so neither crowds the other out. Only the inbound pool is left,
//! and nothing queues ahead in it yet.

use crossbeam_channel::{Receiver, RecvError, Select, Sender, TrySendError};
use strum::{EnumCount, VariantArray};

/// How soon a queued item is taken: none is taken while one of a higher priority waits.
///
/// Highest first: the order of the variants is the order the queues are read in.
#[derive(Clone, Copy, EnumCount, VariantArray)]
enum Priority {
    High,
    Normal,
}

/// How many items each priority's queue holds.
pub(crate) struct PriorityCapacities {
    pub(crate) high: usize,
    pub(crate) normal: usize,
}

impl PriorityCapacities {
    fn of(&self, priority: Priority) -> usize {
        match priority {
            Priority::High => self.high,
            Priority::Normal => self.normal,
        }
    }
}

/// One bounded queue per [`Priority`], each holding what `capacities` gives it.
pub(crate) fn priority_channel<T>(
    capacities: PriorityCapacities,
) -> (PrioritySender<T>, PriorityReceiver<T>) {
    // queue `i` is the variant `i`, so `priority as usize` finds it
    let channels: [_; Priority::COUNT] = std::array::from_fn(|index| {
        crossbeam_channel::bounded(capacities.of(Priority::VARIANTS[index]))
    });
    let receivers = channels.each_ref().map(|(_, receiver)| receiver.clone());
    let senders = channels.map(|(sender, _)| sender);

    (
        PrioritySender { queues: senders },
        PriorityReceiver { queues: receivers },
    )
}

/// The sending half of a [`priority_channel`].
pub(crate) struct PrioritySender<T> {
    /// One queue per priority, highest first.
    queues: [Sender<T>; Priority::COUNT],
}

impl<T> PrioritySender<T> {
    /// Queue `item` to be taken before any item of normal priority; refused when its queue is full.
    pub(crate) fn try_send_high_priority(&self, item: T) -> Result<(), TrySendError<T>> {
        self.try_send(item, Priority::High)
    }

    /// Queue `item` to be taken once no item of high priority waits; refused when its queue is
    /// full.
    pub(crate) fn try_send_normal_priority(&self, item: T) -> Result<(), TrySendError<T>> {
        self.try_send(item, Priority::Normal)
    }

    fn try_send(&self, item: T, priority: Priority) -> Result<(), TrySendError<T>> {
        self.queues[priority as usize].try_send(item)
    }
}

/// The receiving half of a [`priority_channel`]; every clone reads the same queues.
pub(crate) struct PriorityReceiver<T> {
    /// One queue per priority, highest first.
    queues: [Receiver<T>; Priority::COUNT],
}

impl<T> PriorityReceiver<T> {
    /// The next item of the highest priority waiting, blocking until there is one.
    ///
    /// Fails once the sender is gone, possibly before every queue is emptied: a closed queue
    /// counts as ready, so an empty one of a higher priority ends it while lower ones still hold
    /// items.
    pub(crate) fn recv(&self) -> Result<T, RecvError> {
        // biased: of the queues ready, the one added first, which is the highest priority
        let mut select = Select::new_biased();
        for queue in &self.queues {
            select.recv(queue);
        }
        let operation = select.select();
        let index = operation.index();
        operation.recv(&self.queues[index])
    }
}

/// By hand: a derive would ask the items to be `Clone`, which a receiver does not need.
impl<T> Clone for PriorityReceiver<T> {
    fn clone(&self) -> Self {
        PriorityReceiver {
            queues: self.queues.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_of_high_priority_is_taken_ahead_of_those_queued_before_it() {
        let (sender, receiver) = priority_channel(PriorityCapacities { high: 1, normal: 2 });
        sender.try_send_normal_priority("data").unwrap();
        sender.try_send_normal_priority("more data").unwrap();
        sender.try_send_high_priority("batch").unwrap();

        let taken: Vec<_> = (0..3).map(|_| receiver.recv().unwrap()).collect();
        assert_eq!(vec!["batch", "data", "more data"], taken);
    }

    #[test]
    fn a_full_queue_refuses_its_own_priority_only() {
        let (sender, receiver) = priority_channel(PriorityCapacities { high: 1, normal: 1 });
        sender.try_send_normal_priority("data").unwrap();

        assert!(sender.try_send_normal_priority("more data").is_err());
        sender.try_send_high_priority("batch").unwrap();

        // and takes again once there is room
        assert_eq!("batch", receiver.recv().unwrap());
        assert_eq!("data", receiver.recv().unwrap());
        sender.try_send_normal_priority("more data").unwrap();
    }
}
