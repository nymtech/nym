// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! The sphinx packets and reply SURBs of the Lewes Protocol (LP) path, built from bytes.

use std::num::NonZeroU128;
use std::time::Duration;

use nym_lp_data::packet::LpFrame;
use nym_lp_data::packet::frame::{ForwardSphinxFrameAttributes, LpFrameKind};
use nym_sphinx_addressing::clients::Recipient;
use nym_sphinx_anonymous_replies::LpReplySurb;
use nym_sphinx_params::SphinxKeyRotation;
use nym_sphinx_types::{
    Destination, Node as SphinxNode, NymPacket, NymPacketError, PAYLOAD_OVERHEAD_SIZE, Payload,
    SINGLE_SEED_SURB_VERSION, SURBIdentifier, SURBMaterial, SphinxPacket, SurbReplyRecovery,
};
use nym_topology::lp::LpRouteProvider;
use nym_topology::{NodeId, NymTopologyError};
use rand::{CryptoRng, Rng, RngExt};
use tracing::*;

/// A reply SURB for the Lewes Protocol path: what its user is sent, and what its creator keeps to
/// read the reply.
pub struct PreparedLpReplySurb {
    /// Sent to the recipient, in a batch.
    pub surb: LpReplySurb,

    /// Kept by this client, found by the SURB's identifier.
    pub recovery: SurbReplyRecovery,
}

/// Builds the sphinx packets and reply SURBs of the Lewes Protocol path.
pub struct LpPacketPreparer<R> {
    /// Draws routes, sphinx delays, SURB identifiers and the ids fragments are grouped under.
    rng: R,

    /// Whether a route is the egress gateway alone, with no mix hops.
    mix_hops_disabled: bool,

    /// The mean of the delay drawn for each hop.
    average_packet_delay: Duration,
}

impl<R> LpPacketPreparer<R>
where
    R: CryptoRng + Rng,
{
    pub fn new(rng: R, mix_hops_disabled: bool, average_packet_delay: Duration) -> Self {
        LpPacketPreparer {
            rng,
            mix_hops_disabled,
            average_packet_delay,
        }
    }

    /// The RNG the packets are built with, for the caller's own draws.
    pub fn rng(&mut self) -> &mut R {
        &mut self.rng
    }

    /// As [`FragmentPreparer::prepare_chunk_for_sending`], but for the Lewes Protocol path, and
    /// from bytes: `plaintext` is the whole plaintext of the packet, which is built at
    /// `plaintext_size` whatever its length, the sphinx layer padding a shorter one.
    ///
    /// Three differences, all following from the recipient client being the **last sphinx hop**
    /// rather than a destination behind a gateway that does final-hop processing:
    ///
    /// 1. **No SURB-ack.** There is no gateway to peel one off and send it back, and the recipient
    ///    reads the payload directly - a leading ack would simply corrupt the message.
    /// 2. **No payload wrapper.** The ephemeral-DH layer that [`NymPayloadBuilder`] adds exists so
    ///    that a gateway performing final-hop processing cannot read the message. Here the
    ///    recipient performs it, so sphinx's own final layer already gives that and the payload is
    ///    `plaintext` alone.
    /// 3. **The route ends at the recipient**, appended as a hop, rather than at its egress
    ///    gateway.
    ///
    /// The route is always drawn pseudorandomly and no monitoring hook is called, since both read
    /// a [`Fragment`] and `plaintext` is not one.
    ///
    /// Returns the packet framed for the gateway to forward. The frame names the first hop by id,
    /// which is known here because the route was chosen from [`RoutingNode`]s.
    ///
    /// [`FragmentPreparer::prepare_chunk_for_sending`]: crate::preparer::FragmentPreparer::prepare_chunk_for_sending
    /// [`NymPayloadBuilder`]: crate::NymPayloadBuilder
    /// [`Fragment`]: nym_sphinx_chunking::fragment::Fragment
    /// [`RoutingNode`]: nym_topology::RoutingNode
    pub fn prepare_chunk_for_lp(
        &mut self,
        plaintext: &[u8],
        plaintext_size: usize,
        topology: &LpRouteProvider,
        packet_recipient: &Recipient,
    ) -> Result<LpFrame, NymTopologyError> {
        debug!("Preparing chunk for LP sending");

        let destination = packet_recipient.gateway();

        // the path runs through the mix layers and ends at the recipient's egress gateway, which is
        // the hop that can actually reach them
        let mix_path = if self.mix_hops_disabled {
            // the egress is the whole path
            topology.empty_path_to_egress(destination)?
        } else {
            topology.random_path_to_egress(&mut self.rng, destination)?
        };

        let first_hop_id = mix_path
            .first()
            .ok_or(NymTopologyError::NoMixnodesAvailable)?
            .node_id;

        // an `LpRoutingNode` carries no mix address at all, so this cannot name the legacy listener
        let mut route = mix_path
            .into_iter()
            .map(Into::into)
            .collect::<Vec<SphinxNode>>();

        // the recipient is a hop, not merely the destination: on this path it is the one that
        // performs final-hop processing
        route.push(packet_recipient.as_sphinx_node());

        let delays =
            nym_sphinx_routing::generate_hop_delays(self.average_packet_delay, route.len());

        // create the actual sphinx packet here. With valid route and a plaintext that fits,
        // there's absolutely no reason for this call to fail.
        let packet = NymPacket::sphinx_build(
            plaintext_size + PAYLOAD_OVERHEAD_SIZE,
            plaintext,
            &route,
            &packet_recipient.as_sphinx_destination(),
            &delays,
        )?;

        let key_rotation = SphinxKeyRotation::from(topology.current_key_rotation());
        Ok(forward_sphinx_frame(
            key_rotation,
            first_hop_id,
            packet.to_bytes()?,
        ))
    }

    /// Build a single-seed reply SURB over an LP route that ends at `own_address` as its last hop.
    pub fn generate_reply_surb_for_lp(
        &mut self,
        topology: &LpRouteProvider,
        own_address: &Recipient,
    ) -> Result<PreparedLpReplySurb, NymTopologyError> {
        // the reply reaches this client through its own egress gateway
        let mix_path = if self.mix_hops_disabled {
            topology.empty_path_to_egress(own_address.gateway())?
        } else {
            topology.random_path_to_egress(&mut self.rng, own_address.gateway())?
        };

        let first_hop_id = mix_path
            .first()
            .ok_or(NymTopologyError::NoMixnodesAvailable)?
            .node_id;

        let mut route = mix_path
            .into_iter()
            .map(Into::into)
            .collect::<Vec<SphinxNode>>();
        route.push(own_address.as_sphinx_node());

        let delays =
            nym_sphinx_routing::generate_hop_delays(self.average_packet_delay, route.len());

        let identifier: SURBIdentifier = self.rng.random::<NonZeroU128>().get().to_be_bytes();
        let destination = Destination::new(
            own_address.identity().derive_destination_address(),
            identifier,
        );

        let (surb, recovery) =
            SURBMaterial::new(route, delays, destination, SINGLE_SEED_SURB_VERSION)
                .construct_recoverable_SURB()
                .map_err(NymPacketError::from)?;

        Ok(PreparedLpReplySurb {
            surb: LpReplySurb::try_from_surb(surb, first_hop_id)?,
            recovery,
        })
    }
}

/// Build the packet a held SURB carries back, framed for the gateway to forward.
///
/// Built at `plaintext_size` whatever the length of `plaintext`: the sphinx layer pads a shorter
/// one.
pub fn prepare_reply_chunk_for_lp(
    surb: LpReplySurb,
    key_rotation_id: u32,
    plaintext: &[u8],
    plaintext_size: usize,
) -> Result<LpFrame, NymPacketError> {
    let payload = Payload::encapsulate_message(
        plaintext,
        std::slice::from_ref(&*surb.payload_key_seed),
        plaintext_size + PAYLOAD_OVERHEAD_SIZE,
    )?;
    let packet = SphinxPacket {
        header: surb.header,
        payload,
    };

    Ok(forward_sphinx_frame(
        SphinxKeyRotation::from(key_rotation_id),
        surb.first_hop_id,
        packet.to_bytes(),
    ))
}

/// The frame that tells a gateway to forward a sphinx packet to its first hop.
fn forward_sphinx_frame(
    key_rotation: SphinxKeyRotation,
    first_hop_id: NodeId,
    packet: Vec<u8>,
) -> LpFrame {
    let attributes = ForwardSphinxFrameAttributes {
        key_rotation,
        next_hop: first_hop_id,
    };
    LpFrame::new_with_attributes(LpFrameKind::ForwardSphinxPacket, attributes, packet)
}
