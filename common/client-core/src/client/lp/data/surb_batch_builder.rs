// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Building the reply SURB batches Alice's supply orders, on a thread of its own, so the outbound
//! tick never waits for one.

use crossbeam_channel::Receiver;
use nym_client_core_config_types::DebugConfig;
use nym_sphinx::SurbReplyRecovery;
use nym_sphinx::addressing::clients::Recipient;
use nym_sphinx::preparer::lp::LpPacketPreparer;
use rand::{CryptoRng, Rng};
use tracing::{info, warn};

use crate::client::lp::data::shared::LpGatewaySessions;
use crate::client::lp::reply_surbs::SurbBatch;
use crate::client::lp::reply_surbs::controller::{FinishedBatch, ReplySurbController};
use crate::client::lp::reply_surbs::supply::BatchOrder;
use crate::client::topology_control::LpTopologyAccessor;

/// Builds the batches the supply orders and hands each back through the controller.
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

    /// Where the finished batches go.
    controller: ReplySurbController,

    /// The batches the outbound tick orders. The queue closes once the client's outbound handler,
    /// which holds its only sending end, is gone.
    orders: Receiver<BatchOrder>,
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
        controller: ReplySurbController,
        orders: Receiver<BatchOrder>,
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
            controller,
            orders,
        }
    }

    /// Builds the batch `order` asks for and hands it back through the controller; with no session
    /// to the main gateway, or nothing to build it against, the order is dropped.
    pub fn build(&mut self, order: BatchOrder) {
        // 1. the address the batch leaves through, before anything is built for it
        let main_gateway = self.self_address.gateway();
        let Some(gateway_address) = self.sessions.data_address(main_gateway) else {
            warn!("LP reply SURBs: no session with the main gateway {main_gateway}");
            return;
        };

        // 2. the SURBs and their recovery material
        let Some((batch, recoveries)) = self.build_batch(&order) else {
            return;
        };

        // 3. entries before the batch, both through the controller
        let finished = FinishedBatch {
            conversation: order.conversation,
            batch,
            gateway_address,
        };
        self.controller.hand_back_batch(finished, recoveries);
    }

    /// The batch `order` asks for, with the recovery material of its SURBs, all built from one
    /// topology snapshot so that all of them build or none does.
    fn build_batch(&mut self, order: &BatchOrder) -> Option<(SurbBatch, Vec<SurbReplyRecovery>)> {
        let Some(topology) = self.topology_accessor.current_route_provider() else {
            warn!("LP reply SURBs: no topology to build a batch against");
            return None;
        };
        let metadata = topology.metadata();

        let (surbs, recoveries): (Vec<_>, Vec<_>) = (0..order.size)
            .map(|_| {
                self.preparer
                    .generate_reply_surb_for_lp(&topology, &self.self_address)
                    .map(|prepared| (prepared.surb, prepared.recovery))
            })
            .collect::<Result<_, _>>()
            .inspect_err(|err| warn!("LP reply SURBs: could not build a batch: {err}"))
            .ok()?;

        let batch = SurbBatch {
            epoch_id: metadata.absolute_epoch_id,
            key_rotation_id: metadata.key_rotation_id,
            batch_number: order.batch_number,
            surbs,
        };
        Some((batch, recoveries))
    }

    /// Builds what is ordered until the order queue closes.
    pub fn run(mut self) {
        info!("LP reply SURB batch builder: starting");

        while let Ok(order) = self.orders.recv() {
            self.build(order);
        }

        info!("LP reply SURB batch builder: shutdown complete");
    }
}
