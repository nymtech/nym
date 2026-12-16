// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Hiding who is talking to whom: one framed payload becomes a sphinx packet, framed for the
//! gateway to forward.
//!
//! A payload to a recipient draws its route per packet, so the packets of one message do not travel
//! together. The route is drawn and the packet built through
//! [`prepare_chunk_for_lp`](nym_sphinx::preparer::lp::LpPacketPreparer::prepare_chunk_for_lp), as
//! the classic path draws its routes, rather than writing route selection twice.
//!
//! A payload to a sender tag draws no route: it goes back on the reply SURB the payload framing
//! stage took for it, through [`encrypt_reply`], which a provider's pipeline shares.

use nym_lp_data::clients::traits::{ClientWrappingPipeline, RoutingSecurity};
use nym_lp_data::packet::FRAMES_PER_SPHINX_PACKET;
use nym_lp_data::{AddressedTimedData, AddressedTimedPayload, PipelinePayload};
use nym_sphinx::addressing::clients::Recipient;
use rand::{CryptoRng, Rng};
use tracing::warn;

use super::LpOutboundPipeline;
use crate::client::lp::stages::payload_framing::{LpFramedDestination, LpFramedOptions};
use crate::client::lp::stages::routing_security::{self, encrypt_reply};

impl<R> RoutingSecurity<LpFramedOptions> for LpOutboundPipeline<R>
where
    R: CryptoRng + Rng,
{
    const OVERHEAD_SIZE: usize = routing_security::OVERHEAD_SIZE;
    const NB_FRAMES: usize = FRAMES_PER_SPHINX_PACKET;

    /// Wrap one payload in a sphinx packet, routed to its recipient or built from the reply SURB
    /// taken for it, and frame it for the gateway. A payload that cannot be wrapped comes to
    /// nothing.
    fn encrypt(
        &mut self,
        input: PipelinePayload<LpFramedOptions>,
    ) -> Option<AddressedTimedPayload> {
        // every packet is built at the full framed size, so the sphinx layer pads a shorter one
        let plaintext_size = Self::framed_payload_size();

        let destination = input.options.destination;
        let payload =
            AddressedTimedData::new_addressed(input.data.timestamp, input.data.data, input.dst);

        match destination {
            LpFramedDestination::Recipient(recipient) => {
                self.encrypt_forward(&recipient, payload, plaintext_size)
            }
            LpFramedDestination::ReplySurb {
                surb,
                key_rotation_id,
            } => encrypt_reply(*surb, key_rotation_id, payload, plaintext_size),
        }
    }
}

impl<R> LpOutboundPipeline<R>
where
    R: CryptoRng + Rng,
{
    /// `payload` in a sphinx packet on a fresh route to `recipient`, so the packets of one message
    /// do not travel together; `None` when there is no route or the packet cannot be built.
    fn encrypt_forward(
        &mut self,
        recipient: &Recipient,
        payload: AddressedTimedPayload,
        plaintext_size: usize,
    ) -> Option<AddressedTimedPayload> {
        let Some(topology) = self.topology_accessor.current_route_provider() else {
            warn!("LP outbound: no topology to route against yet");
            return None;
        };

        let frame = self
            .preparer
            .prepare_chunk_for_lp(&payload.data.data, plaintext_size, &topology, recipient)
            .inspect_err(|err| warn!("LP outbound: could not build a packet to {recipient}: {err}"))
            .ok()?;

        Some(AddressedTimedData::new_addressed(
            payload.data.timestamp,
            frame.to_bytes(),
            payload.dst,
        ))
    }
}
