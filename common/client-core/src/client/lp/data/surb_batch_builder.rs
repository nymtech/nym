// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Building reply SURB batches ahead of need, on a thread of its own, so the outbound tick never
//! waits for one: the builder keeps full the buffer of ready batches Alice's supply issues from.

use std::time::Duration;

use nym_client_core_config_types::DebugConfig;
use nym_sphinx::addressing::clients::Recipient;
use nym_sphinx::preparer::lp::LpPacketPreparer;
use rand::{CryptoRng, Rng};
use tokio::sync::mpsc;
use tracing::{info, warn};

use crate::client::lp::data::shared::LpGatewaySessions;
use crate::client::lp::reply_surbs::ReadyBatch;
use crate::client::topology_control::LpTopologyAccessor;

/// How long the builder waits before it tries again when it cannot build a batch.
const BUILD_RETRY_WAIT: Duration = Duration::from_secs(1);

/// Keeps a buffer of ready batches full until it closes.
///
/// Only a client runs one: a provider builds no SURBs.
pub struct SurbBatchBuilder<R> {
    /// Builds the SURBs.
    preparer: LpPacketPreparer<R>,

    /// Where routes and the epoch come from, read once per batch.
    topology_accessor: LpTopologyAccessor,

    /// Where the main gateway's data address is looked up.
    sessions: LpGatewaySessions,

    /// This client's address: where the SURBs lead, and the main gateway every batch leaves
    /// through.
    self_address: Recipient,

    /// SURBs in every batch.
    batch_size: usize,

    /// The buffer's sending end. The buffer closes once the reply SURB controller, which holds
    /// its receiving end, is gone.
    ready_batches: mpsc::Sender<ReadyBatch>,
}

impl<R> SurbBatchBuilder<R>
where
    R: CryptoRng + Rng,
{
    pub fn new(
        rng: R,
        debug_config: DebugConfig,
        topology_accessor: LpTopologyAccessor,
        sessions: LpGatewaySessions,
        self_address: Recipient,
        batch_size: usize,
        ready_batches: mpsc::Sender<ReadyBatch>,
    ) -> Self {
        SurbBatchBuilder {
            preparer: LpPacketPreparer::new(
                rng,
                debug_config.traffic.disable_mix_hops,
                debug_config.traffic.average_packet_delay,
            ),
            topology_accessor,
            sessions,
            self_address,
            batch_size,
            ready_batches,
        }
    }

    /// A ready batch: its SURBs and their recovery material, all built from one topology snapshot
    /// so that all of them build or none does, with the main gateway's data address. `None` with
    /// no session with the main gateway, or nothing to build against.
    pub fn build_batch(&mut self) -> Option<ReadyBatch> {
        // 1. the address the batch leaves through, before anything is built for it
        let main_gateway = self.self_address.gateway();
        let Some(gateway_address) = self.sessions.data_address(main_gateway) else {
            warn!("LP reply SURBs: no session with the main gateway {main_gateway}");
            return None;
        };

        // 2. one topology snapshot for the whole batch
        let Some(topology) = self.topology_accessor.current_route_provider() else {
            warn!("LP reply SURBs: no topology to build a batch against");
            return None;
        };
        let metadata = topology.metadata();

        // 3. the SURBs and their recovery material
        let (surbs, recoveries): (Vec<_>, Vec<_>) = (0..self.batch_size)
            .map(|_| {
                self.preparer
                    .generate_reply_surb_for_lp(&topology, &self.self_address)
                    .map(|prepared| (prepared.surb, prepared.recovery))
            })
            .collect::<Result<_, _>>()
            .inspect_err(|err| warn!("LP reply SURBs: could not build a batch: {err}"))
            .ok()?;

        Some(ReadyBatch {
            surbs,
            recoveries,
            epoch_id: metadata.absolute_epoch_id,
            key_rotation_id: metadata.key_rotation_id,
            gateway_address,
        })
    }

    /// Keeps the buffer full until it closes: blocks while it is full, and tries again after a
    /// wait when a batch cannot be built.
    pub fn run(mut self) {
        info!("LP reply SURB batch builder: starting");

        while !self.ready_batches.is_closed() {
            let Some(batch) = self.build_batch() else {
                std::thread::sleep(BUILD_RETRY_WAIT);
                continue;
            };
            if self.ready_batches.blocking_send(batch).is_err() {
                break;
            }
        }

        info!("LP reply SURB batch builder: shutdown complete");
    }
}
