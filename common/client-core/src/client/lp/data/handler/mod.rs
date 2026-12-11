// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! The clock the LP data plane runs on.
//!
//! The handler owns both directions - [`inbound`] and [`outbound`] - and does nothing but tick them.
//! Everything else is theirs: their channels, their worker pools, their buffers. Neither calls the
//! other; what they share is state behind handles: the sessions, the reply SURBs held for sender
//! tags, which inbound files and outbound takes, and the recovery material of the SURBs this client
//! sent, which outbound enters and inbound takes.

use std::time::Instant;

use nym_task::{ShutdownToken, ShutdownTracker};
use tokio::time::{MissedTickBehavior, interval};
use tracing::info;

use crate::client::lp::constants::PIPELINE_TICKING_DURATION;
use crate::client::lp::data::handler::inbound::ClientInbound;
use crate::client::lp::data::handler::outbound::ClientOutbound;

pub mod error;
pub mod inbound;
pub mod messages;
pub mod outbound;
pub mod pipeline;
mod priority_channel;
pub mod processing;
mod worker_pool;

#[cfg(test)]
mod test_network;
#[cfg(test)]
mod tests;

/// Drives the LP data plane, one millisecond at a time.
///
/// Per-packet work is fanned out across worker pools spawned on the shared blocking pool tracked by
/// the surrounding [`ShutdownTracker`], so this loop mostly moves things between queues. The one
/// exception is a reply to a sender tag, which the outbound tick wraps itself: a chunk of it can
/// wait for a SURB until a later tick, and a packet built from a SURB needs no key exchange.
pub(crate) struct LpDataHandler {
    inbound: ClientInbound,
    outbound: ClientOutbound,
    shutdown: ShutdownToken,
}

impl LpDataHandler {
    pub(crate) fn new(
        inbound: ClientInbound,
        outbound: ClientOutbound,
        shutdown_tracker: &ShutdownTracker,
    ) -> Self {
        LpDataHandler {
            inbound,
            outbound,
            shutdown: shutdown_tracker.clone_shutdown_token(),
        }
    }

    pub(crate) async fn run(&mut self) {
        info!(
            inbound_workers = self.inbound.worker_count(),
            outbound_workers = self.outbound.worker_count(),
            "LP data handler: starting"
        );
        let mut ticking_interval = interval(PIPELINE_TICKING_DURATION);
        ticking_interval.set_missed_tick_behavior(MissedTickBehavior::Delay);

        loop {
            tokio::select! {
                biased;
                _ = self.shutdown.cancelled() => {
                    info!("LP data handler: received shutdown signal");
                    break;
                }

                timestamp = ticking_interval.tick() => {
                    // Tokio instant into std::time::Instant
                    let now: Instant = timestamp.into();

                    self.inbound.tick(now);
                    self.outbound.tick(now);
                }
            }
        }

        // Workers will stop because we are dropping the receiving channels
        info!("LP data handler: shutdown complete");
    }
}
