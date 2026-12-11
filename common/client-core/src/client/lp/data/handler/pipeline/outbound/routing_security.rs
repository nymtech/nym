// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Hiding who is talking to whom: one chunk becomes a sphinx packet, framed for the gateway to
//! forward.
//!
//! The route is drawn per chunk, so the fragments of one message do not travel together. Drawing it
//! and building the packet is [`FragmentPreparer`]'s job, which the pipeline implements below by
//! answering what the sphinx layer needs from the client's config. The pipeline *is* the preparer,
//! which is what lets this stage share
//! [`prepare_chunk_for_lp`](FragmentPreparer::prepare_chunk_for_lp) with the classic path rather
//! than writing route selection twice.
//!
//! A chunk to a sender tag draws no route: it takes a reply SURB through the
//! [`AnonymousReplyPreparer`](super::super::routing_security::AnonymousReplyPreparer) it shares with
//! a provider's pipeline.
//!
//! As that [`FragmentPreparer`] the pipeline also builds the reply SURBs of the batches this client
//! sends.

use std::time::{Duration, Instant};

use nym_lp_data::PipelinePayload;
use nym_lp_data::clients::traits::RoutingSecurity;
use nym_lp_data::packet::FRAMES_PER_SPHINX_PACKET;
use nym_sphinx::preparer::FragmentPreparer;
use rand::{CryptoRng, Rng};
use tracing::warn;

use super::{LpDestination, LpOutboundOptions, LpOutboundPipeline};
use crate::client::lp::data::handler::error::LpDataHandlerError;
use crate::client::lp::data::handler::pipeline::routing_security::{self, SphinxPacketKind};
use crate::client::lp::reply_surbs::SurbBatch;
use crate::client::lp::reply_surbs::supply::BatchOrder;

impl<R> RoutingSecurity<LpOutboundOptions> for LpOutboundPipeline<R>
where
    R: CryptoRng + Rng,
{
    type OverheadKind = SphinxPacketKind;

    fn overhead_kind(&self, options: &LpOutboundOptions) -> SphinxPacketKind {
        options.destination.sphinx_packet_kind()
    }

    fn overhead_size(&self, kind: SphinxPacketKind) -> usize {
        routing_security::overhead_size(kind)
    }

    fn nb_frames(&self) -> usize {
        FRAMES_PER_SPHINX_PACKET
    }

    /// Wrap one chunk in a sphinx packet, to its recipient or through a reply SURB held for its
    /// sender tag, and frame it for the gateway. With no chunk, release the replies held earlier.
    ///
    /// A chunk that cannot be routed comes to nothing.
    fn encrypt(
        &mut self,
        input: Option<PipelinePayload<LpOutboundOptions>>,
        timestamp: Instant,
    ) -> Vec<PipelinePayload<LpOutboundOptions>> {
        let Some(input) = input else {
            return match self.anonymous_reply_preparer.as_mut() {
                Some(preparer) => preparer.release_held(timestamp),
                None => Vec::new(),
            };
        };

        let recipient = match input.options.destination {
            LpDestination::Recipient(recipient) => recipient,
            LpDestination::SenderTag(tag) => {
                // only the pipeline the outbound tick runs has one, and only it is sent these
                let Some(preparer) = self.anonymous_reply_preparer.as_mut() else {
                    warn!(
                        "LP outbound: dropping a chunk to {tag}: this pipeline holds no reply SURBs"
                    );
                    return Vec::new();
                };
                return preparer.encrypt(tag, input, timestamp);
            }
        };

        let Ok(fragment) =
            nym_sphinx::chunking::fragment::Fragment::try_from_bytes(&input.data.data)
                .inspect_err(|err| warn!("LP outbound: our own chunk did not parse back: {err}"))
        else {
            return Vec::new();
        };

        let Some(topology) = self.topology_accessor.current_route_provider() else {
            warn!("LP outbound: no topology to route against yet");
            return Vec::new();
        };

        // a fresh route per fragment, so they do not travel together
        let Ok(prepared) = self
            .prepare_chunk_for_lp(fragment, &topology, &recipient)
            .inspect_err(|err| warn!("LP outbound: no route to {recipient}: {err}"))
        else {
            return Vec::new();
        };

        let Ok(frame) = prepared
            .into_lp_frame()
            .inspect_err(|err| warn!("LP outbound: malformed sphinx packet: {err}"))
        else {
            return Vec::new();
        };

        vec![PipelinePayload::new(
            input.data.timestamp,
            frame.to_bytes(),
            input.options,
            input.dst,
        )]
    }
}

/// What the sphinx layer needs to know, answered from the client's config.
impl<R> FragmentPreparer for LpOutboundPipeline<R>
where
    R: CryptoRng + Rng,
{
    type Rng = R;

    fn mix_hops_disabled(&self) -> bool {
        self.debug_config.traffic.disable_mix_hops
    }

    fn deterministic_route_selection(&self) -> bool {
        self.debug_config.traffic.deterministic_route_selection
    }

    fn rng(&mut self) -> &mut Self::Rng {
        &mut self.rng
    }

    fn nonce(&self) -> i32 {
        self.nonce
    }

    fn average_packet_delay(&self) -> Duration {
        self.debug_config.traffic.average_packet_delay
    }

    /// Nothing on this path is SURB-acknowledged, so no ack is ever built with this - see the
    /// [module docs](super).
    fn average_ack_delay(&self) -> Duration {
        self.debug_config.acknowledgements.average_ack_delay
    }
}

impl<R> LpOutboundPipeline<R>
where
    R: CryptoRng + Rng,
{
    /// The batch `order` asks for, its SURBs built from one topology snapshot, so that all of them
    /// build or none does, and their recovery material entered before the batch can be sent.
    pub(super) fn build_surb_batch(
        &mut self,
        order: &BatchOrder,
    ) -> Result<SurbBatch, LpDataHandlerError> {
        let topology = self
            .topology_accessor
            .current_route_provider()
            .ok_or_else(|| LpDataHandlerError::other("no topology to build reply SURBs against"))?;
        let metadata = topology.metadata();
        let self_address = self.self_address;

        let (surbs, recoveries): (Vec<_>, Vec<_>) = (0..order.size)
            .map(|_| {
                self.generate_reply_surb_for_lp(&topology, &self_address)
                    .map(|prepared| (prepared.surb, prepared.recovery))
            })
            .collect::<Result<_, _>>()
            .map_err(|err| {
                LpDataHandlerError::other(format!("could not build reply SURBs: {err}"))
            })?;

        self.recovery_store.insert_batch(
            &order.conversation,
            metadata.absolute_epoch_id,
            recoveries,
        );

        Ok(SurbBatch {
            epoch_id: metadata.absolute_epoch_id,
            key_rotation_id: metadata.key_rotation_id,
            batch_number: order.batch_number,
            surbs,
        })
    }
}
