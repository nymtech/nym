// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Poisson cover traffic generator.
//!
//! Implements the [`Obfuscation`] trait for [`SphinxClient`] using two
//! independent Poisson processes:
//!
//! * **Main loop** — schedules one slot per inter-arrival time drawn from an
//!   exponential distribution.  Real messages are injected into these slots; if
//!   no real message is ready when a slot fires, a cover-traffic payload is sent
//!   instead.
//! * **Secondary loop** — independently fires cover-traffic packets at a lower
//!   rate, providing additional traffic volume that is independent of the main
//!   loop's cadence.
//!
//! Together the two loops ensure that an observer cannot determine from traffic
//! patterns alone whether the client is actively sending real messages.
//!
//! [`SphinxClient`]: super::SphinxClient

use std::{sync::Arc, time::Instant};

use nym_lp_data::{PipelinePayload, clients::traits::Obfuscation};
use nym_sphinx::cover::LOOP_COVER_MESSAGE_PAYLOAD;
use rand::rngs::StdRng;

use crate::{
    client::sphinx::SphinxInputOptions,
    helpers,
    topology::directory::{Directory, DirectoryClient},
};

/// Two-loop Poisson cover traffic generator.
///
/// Maintains two independent next-fire timestamps — one for the main sending
/// loop and one for the secondary cover loop — and advances them by independent
/// exponential delays on each firing.
pub struct PoissonCoverTraffic {
    cover_dst: DirectoryClient,
    directory: Arc<Directory>,
    /// Timestamp at which the main loop next fires (real or cover packet).
    main_loop_next_timestamp: Instant,
    /// Timestamp at which the secondary cover loop next fires.
    secondary_loop_next_timestamp: Instant,
    /// Random number generator used for exponential delay sampling.
    rng: StdRng,
}

impl PoissonCoverTraffic {
    /// Construct a new cover traffic generator.
    ///
    /// Both loops are initialised to fire immediately at `current_timestamp` so
    /// that cover traffic begins on the very first tick.
    pub fn new(
        cover_dst: DirectoryClient,
        directory: Arc<Directory>,
        current_timestamp: Instant,
        rng: StdRng,
    ) -> Self {
        Self {
            cover_dst,
            directory,
            main_loop_next_timestamp: current_timestamp,
            secondary_loop_next_timestamp: current_timestamp,
            rng,
        }
    }

    /// Build [`SphinxInputOptions`] for a self-addressed cover-traffic packet.
    ///
    /// The destination is set to this client's own address and the first hop is
    /// chosen at random from the directory, matching the real-message behaviour.
    pub fn cover_traffic_options(&mut self) -> SphinxInputOptions {
        SphinxInputOptions {
            dst: self.cover_dst,
            first_hop: self.directory.random_next_hop(&mut self.rng),
        }
    }

    /// The main loop's next slot, never before `now`.
    ///
    /// Slots that elapsed unused are dropped rather than handed out late, which would send what
    /// takes them together instead of spaced out. The gaps are memoryless, so drawing the next
    /// slot afresh from `now` keeps the process Poisson. A slot already reserved ahead of `now` is
    /// kept.
    fn main_loop_slot(&mut self, now: Instant) -> Instant {
        if self.main_loop_next_timestamp < now {
            self.main_loop_next_timestamp =
                now + helpers::exponential_delay(&mut self.rng, helpers::SENDING_DELAY_MEAN);
        }
        self.main_loop_next_timestamp
    }
}

impl Obfuscation<SphinxInputOptions> for PoissonCoverTraffic {
    /// Produce the set of payloads to send at `timestamp`.
    ///
    /// Called once per tick with an optional real message (`input`).  May
    /// return zero, one, or two payloads depending on which loops fire and
    /// whether a real message is available.
    fn obfuscate(
        &mut self,
        input: Option<PipelinePayload<SphinxInputOptions>>,
        timestamp: Instant,
    ) -> Vec<PipelinePayload<SphinxInputOptions>> {
        let mut output = Vec::new();

        // Secondary cover traffic loop
        // We should not schedule those in advance, because backpressure can't tell if it has real or cover traffic.
        if timestamp >= self.secondary_loop_next_timestamp {
            let cover_options = self.cover_traffic_options();
            output.push(PipelinePayload::new(
                timestamp,
                LOOP_COVER_MESSAGE_PAYLOAD.to_vec(),
                cover_options,
                cover_options.first_hop.addr,
            ));
            // drawn from now rather than from the deadline, so slots elapsed since are dropped
            // instead of firing one per tick
            self.secondary_loop_next_timestamp = timestamp
                + helpers::exponential_delay(&mut self.rng, helpers::COVER_TRAFFIC_DELAY_MEAN);
        }

        // Main cover traffic loop

        match input {
            // If we have a message, schedule it for the next slot, prepare the following one
            Some(real_message) => {
                let slot = self.main_loop_slot(timestamp);
                output.push(real_message.with_timestamp(slot));
                self.main_loop_next_timestamp +=
                    helpers::exponential_delay(&mut self.rng, helpers::SENDING_DELAY_MEAN);
            }
            // No message, but we need to send something => Send cover traffic right away, prepare next slot
            None if timestamp >= self.main_loop_next_timestamp => {
                let cover_options = self.cover_traffic_options();
                output.push(PipelinePayload::new(
                    timestamp,
                    LOOP_COVER_MESSAGE_PAYLOAD.to_vec(),
                    cover_options,
                    cover_options.first_hop.addr,
                ));
                // drawn from now, so slots elapsed since the deadline are dropped
                self.main_loop_next_timestamp = timestamp
                    + helpers::exponential_delay(&mut self.rng, helpers::SENDING_DELAY_MEAN);
            }
            // No message, not the time to send anything, nothing to do
            None => {}
        }

        output
    }
}
