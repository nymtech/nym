// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Alice's recovery material for the SURBs she has issued. Client-only.

use super::supply::SharedConversation;
use nym_mixnet_contract_common::EpochId;
use nym_sphinx::anonymous_replies::requests::AnonymousSenderTag;
use nym_sphinx::{SURBIdentifier, SurbReplyRecovery};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

/// The recovery material of a SURB whose reply has arrived, with the conversation it was issued
/// in and the epoch it was built in.
pub struct TakenRecovery {
    pub recovery: SurbReplyRecovery,

    pub conversation: SharedConversation,

    pub epoch_id: EpochId,
}

/// The recovery material of every SURB Alice has issued and not yet seen a reply on, found by the
/// SURB's identifier.
#[derive(Default)]
pub struct ReplySurbRecoveryStore {
    entries: HashMap<SURBIdentifier, RecoveryEntry>,

    /// Every conversation an entry names, by its sender tag.
    conversations: HashMap<AnonymousSenderTag, SharedConversation>,

    /// Entries of epochs before this one have been dropped.
    first_recoverable: EpochId,
}

impl ReplySurbRecoveryStore {
    /// Enters the recovery material of a batch built in `epoch_id` for `conversation`.
    pub fn insert_batch(
        &mut self,
        conversation: &SharedConversation,
        epoch_id: EpochId,
        recoveries: Vec<SurbReplyRecovery>,
    ) {
        let sender_tag = conversation.sender_tag();
        self.conversations
            .entry(sender_tag)
            .or_insert_with(|| conversation.clone());

        for recovery in recoveries {
            self.entries.insert(
                *recovery.identifier(),
                RecoveryEntry {
                    recovery,
                    sender_tag,
                    epoch_id,
                },
            );
        }
    }

    /// Takes out the entry for `identifier`, so that a SURB's reply is recovered at most once.
    pub fn take(&mut self, identifier: &SURBIdentifier) -> Option<TakenRecovery> {
        let entry = self.entries.remove(identifier)?;
        let conversation = self.conversations.get(&entry.sender_tag)?.clone();
        Some(TakenRecovery {
            recovery: entry.recovery,
            conversation,
            epoch_id: entry.epoch_id,
        })
    }

    /// Drops the entries of every epoch before `first_recoverable`, whose replies can no longer
    /// arrive. Walks the entries only when `first_recoverable` has moved, once an epoch.
    pub fn drop_expired(&mut self, first_recoverable: EpochId) {
        if first_recoverable <= self.first_recoverable {
            return;
        }
        self.first_recoverable = first_recoverable;
        self.entries
            .retain(|_, entry| entry.epoch_id >= first_recoverable);
    }
}

/// The recovery store, shared by the outbound workers that enter batches, the inbound workers that
/// take a reply's entry and the outbound tick that drops expired ones.
#[derive(Clone, Default)]
pub struct SharedReplySurbRecoveryStore {
    inner: Arc<Mutex<ReplySurbRecoveryStore>>,
}

impl SharedReplySurbRecoveryStore {
    /// Enters the recovery material of a batch built in `epoch_id` for `conversation`.
    pub fn insert_batch(
        &self,
        conversation: &SharedConversation,
        epoch_id: EpochId,
        recoveries: Vec<SurbReplyRecovery>,
    ) {
        self.lock().insert_batch(conversation, epoch_id, recoveries);
    }

    /// Takes out the entry for `identifier`, so that a SURB's reply is recovered at most once.
    pub fn take(&self, identifier: &SURBIdentifier) -> Option<TakenRecovery> {
        self.lock().take(identifier)
    }

    /// Drops the entries of every epoch before `first_recoverable`, whose replies can no longer
    /// arrive.
    pub fn drop_expired(&self, first_recoverable: EpochId) {
        self.lock().drop_expired(first_recoverable);
    }

    #[expect(clippy::unwrap_used)]
    fn lock(&self) -> MutexGuard<'_, ReplySurbRecoveryStore> {
        // SAFETY: everything done under this lock is bookkeeping that cannot panic, so it cannot
        // be poisoned by our own code
        self.inner.lock().unwrap()
    }
}

/// One SURB's recovery material, with the sender tag of the conversation it was issued in.
struct RecoveryEntry {
    recovery: SurbReplyRecovery,

    sender_tag: AnonymousSenderTag,

    /// The epoch the SURB was built in.
    epoch_id: EpochId,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::lp::reply_surbs::test_helpers::{KNOWN_EPOCH, conversation, recovery};
    use std::time::Instant;

    #[test]
    fn an_entry_is_taken_once_and_expires_with_its_epoch() {
        let conversation = conversation(Instant::now());
        let mut store = ReplySurbRecoveryStore::default();
        store.insert_batch(
            &conversation,
            KNOWN_EPOCH,
            vec![recovery([1; 16]), recovery([2; 16])],
        );
        store.insert_batch(&conversation, KNOWN_EPOCH + 1, vec![recovery([3; 16])]);

        let taken = store.take(&[1; 16]).unwrap();
        assert_eq!(KNOWN_EPOCH, taken.epoch_id);
        assert!(store.take(&[1; 16]).is_none());

        store.drop_expired(KNOWN_EPOCH + 1);
        assert!(store.take(&[2; 16]).is_none());
        assert!(store.take(&[3; 16]).is_some());
    }
}
