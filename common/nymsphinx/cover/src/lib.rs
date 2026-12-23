// Copyright 2021 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use nym_crypto::asymmetric::{ed25519, x25519};
use nym_crypto::shared_key::new_ephemeral_shared_key;
use nym_crypto::symmetric::stream_cipher;
use nym_sphinx_acknowledgements::AckKey;
use nym_sphinx_acknowledgements::surb_ack::{SurbAck, SurbAckRecoveryError};
use nym_sphinx_addressing::clients::Recipient;
use nym_sphinx_addressing::nodes::{DESTINATION_TO_DROP_PACKETS_BYTES, NymNodeRoutingAddress};
use nym_sphinx_chunking::fragment::COVER_FRAG_ID;
use nym_sphinx_forwarding::packet::MixPacket;
use nym_sphinx_params::packet_sizes::PacketSize;
use nym_sphinx_params::{
    PacketEncryptionAlgorithm, PacketHkdfAlgorithm, PacketType, SphinxKeyRotation,
};
use nym_sphinx_types::{Node, NymPacket};
use nym_topology::{NymRouteProvider, NymTopologyError};
use rand::CryptoRng;
use rand::seq::IteratorRandom;

use std::time;
use thiserror::Error;

pub const COVER_MESSAGE_PAYLOAD: &[u8] = b"The cake is a lie!";

pub enum CoverType {
    Loop,
    Drop,
}

#[derive(Debug, Error)]
pub enum CoverMessageError {
    #[error("Could not construct cover message due to invalid topology - {0}")]
    InvalidTopologyError(#[from] NymTopologyError),

    #[error("SurbAck: {0}")]
    SurbAck(#[from] SurbAckRecoveryError),

    #[error("NymPacket: {0}")]
    NymPacket(#[from] nym_sphinx_types::NymPacketError),
}

pub fn generate_cover_surb_ack<R>(
    rng: &mut R,
    topology: &NymRouteProvider,
    ack_key: &AckKey,
    full_address: &Recipient,
    average_ack_delay: time::Duration,
    packet_type: PacketType,
) -> Result<SurbAck, CoverMessageError>
where
    R: CryptoRng,
{
    Ok(SurbAck::construct_legacy(
        rng,
        full_address,
        ack_key,
        COVER_FRAG_ID.to_bytes(),
        average_ack_delay,
        topology,
        packet_type,
        false, // make sure mix hops are enabled
    )?)
}

#[deprecated(note = "use generate_cover_surb_ack instead")]
pub fn generate_loop_cover_surb_ack<R>(
    rng: &mut R,
    topology: &NymRouteProvider,
    ack_key: &AckKey,
    full_address: &Recipient,
    average_ack_delay: time::Duration,
    packet_type: PacketType,
) -> Result<SurbAck, CoverMessageError>
where
    R: CryptoRng,
{
    generate_cover_surb_ack(
        rng,
        topology,
        ack_key,
        full_address,
        average_ack_delay,
        packet_type,
    )
}

#[allow(clippy::too_many_arguments)]
fn cover_packet<R>(
    rng: &mut R,
    topology: &NymRouteProvider,
    surb_ack: SurbAck,
    full_address: &Recipient,
    average_packet_delay: time::Duration,
    packet_size: PacketSize,
) -> Result<MixPacket, CoverMessageError>
where
    R: CryptoRng,
{
    let route = topology.random_route_to_egress(rng, full_address.gateway())?;
    let key_rotation = SphinxKeyRotation::from(topology.current_key_rotation());

    generate_packet_on_route(
        rng,
        &route,
        surb_ack,
        COVER_MESSAGE_PAYLOAD,
        full_address,
        average_packet_delay,
        packet_size,
        key_rotation,
    )
}

#[allow(clippy::too_many_arguments)]
#[deprecated(note = "use generate_cover_packet instead")]
pub fn generate_loop_cover_packet<R>(
    rng: &mut R,
    topology: &NymRouteProvider,
    ack_key: &AckKey,
    full_address: &Recipient,
    average_ack_delay: time::Duration,
    average_packet_delay: time::Duration,
    packet_size: PacketSize,
    packet_type: PacketType,
) -> Result<MixPacket, CoverMessageError>
where
    R: CryptoRng,
{
    let surb_ack = generate_cover_surb_ack(
        rng,
        topology,
        ack_key,
        full_address,
        average_ack_delay,
        packet_type,
    )?;
    cover_packet(
        rng,
        topology,
        surb_ack,
        full_address,
        average_packet_delay,
        packet_size,
    )
}

fn dummy_pub_keys() -> (ed25519::PublicKey, x25519::PublicKey) {
    (
        ed25519::PublicKey::from_bytes(&DESTINATION_TO_DROP_PACKETS_BYTES).unwrap(),
        x25519::PublicKey::from_bytes(&DESTINATION_TO_DROP_PACKETS_BYTES).unwrap(),
    )
}

// r[impl NYM-REQ-00636]
// r[impl NYM-REQ-00638]
// r[impl NYM-REQ-00640]
// r[impl NYM-REQ-00647]
#[allow(clippy::too_many_arguments)]
pub fn generate_cover_packet<R>(
    rng: &mut R,
    topology: &NymRouteProvider,
    ack_key: &AckKey,
    full_address: &Recipient,
    average_ack_delay: time::Duration,
    average_packet_delay: time::Duration,
    packet_size: PacketSize,
    packet_type: PacketType,
    cover_type: CoverType,
) -> Result<MixPacket, CoverMessageError>
where
    R: CryptoRng,
{
    let surb_ack = generate_cover_surb_ack(
        rng,
        topology,
        ack_key,
        full_address,
        average_ack_delay,
        packet_type,
    )?;

    let full_address = match cover_type {
        CoverType::Loop => full_address,
        CoverType::Drop => {
            let (client_id_pub_key, client_enc_pub_key) = dummy_pub_keys();
            let gateway = topology
                .topology
                .all_gateways()
                .choose(rng)
                .map(|gw| gw.identity())
                .unwrap_or(full_address.gateway());
            &Recipient::new(client_id_pub_key, client_enc_pub_key, gateway)
        }
    };

    cover_packet(
        rng,
        topology,
        surb_ack,
        full_address,
        average_packet_delay,
        packet_size,
    )
}

/// Builds a loop packet carrying `content` on a route that ends at the sender's own gateway.
#[allow(clippy::too_many_arguments)]
#[deprecated(note = "use generate_packet_on_route instead")]
pub fn generate_loop_packet_on_route<R>(
    rng: &mut R,
    route: &[Node],
    surb_ack: SurbAck,
    content: &[u8],
    full_address: &Recipient,
    average_packet_delay: time::Duration,
    packet_size: PacketSize,
    key_rotation: SphinxKeyRotation,
) -> Result<MixPacket, CoverMessageError>
where
    R: CryptoRng,
{
    generate_packet_on_route(
        rng,
        route,
        surb_ack,
        content,
        full_address,
        average_packet_delay,
        packet_size,
        key_rotation,
    )
}

/// Builds a packet carrying `content` on a route that ends at the specified recipient
#[allow(clippy::too_many_arguments)]
pub fn generate_packet_on_route<R>(
    rng: &mut R,
    route: &[Node],
    surb_ack: SurbAck,
    content: &[u8],
    full_address: &Recipient,
    average_packet_delay: time::Duration,
    packet_size: PacketSize,
    key_rotation: SphinxKeyRotation,
) -> Result<MixPacket, CoverMessageError>
where
    R: CryptoRng,
{
    // we don't care about total ack delay - we will not be retransmitting it anyway
    let (_, ack_bytes) = surb_ack.prepare_for_sending()?;

    // a cover packet can't be distinguishable from normal traffic, so we have to go through
    // all the effort of key generation, encryption, etc.
    let (ephemeral_keypair, shared_key) = new_ephemeral_shared_key::<
        PacketEncryptionAlgorithm,
        PacketHkdfAlgorithm,
        _,
    >(rng, full_address.encryption_key());

    let public_key_bytes = ephemeral_keypair.public_key().to_bytes();

    let cover_size = packet_size.plaintext_size() - public_key_bytes.len() - ack_bytes.len();

    // one byte is the padding delimiter
    debug_assert!(
        content.len() < cover_size,
        "the content of a cover packet does not fit in it"
    );
    let mut cover_content: Vec<_> = content
        .iter()
        .cloned()
        .chain(std::iter::once(1))
        .chain(std::iter::repeat(0))
        .take(cover_size)
        .collect();

    let zero_iv = stream_cipher::zero_iv::<PacketEncryptionAlgorithm>();
    stream_cipher::encrypt_in_place::<PacketEncryptionAlgorithm>(
        &shared_key,
        &zero_iv,
        &mut cover_content,
    );

    // combine it together as follows:
    // SURB_ACK_FIRST_HOP || SURB_ACK_DATA || EPHEMERAL_KEY || COVER_CONTENT
    // (note: surb_ack_bytes contains SURB_ACK_FIRST_HOP || SURB_ACK_DATA )
    let packet_payload: Vec<_> = ack_bytes
        .into_iter()
        .chain(ephemeral_keypair.public_key().to_bytes().iter().cloned())
        .chain(cover_content)
        .collect();

    let delays = nym_sphinx_routing::generate_hop_delays(average_packet_delay, route.len());
    let destination = full_address.as_sphinx_destination();

    let first_hop_address =
        NymNodeRoutingAddress::try_from(route.first().unwrap().address).unwrap();

    // once merged, that's an easy rng injection point for sphinx packets : )
    let packet = NymPacket::sphinx_build_legacy(
        packet_size.payload_size(),
        packet_payload,
        route,
        &destination,
        &delays,
    )?;

    Ok(MixPacket::new(
        first_hop_address,
        packet,
        PacketType::Mix,
        key_rotation,
    ))
}

/// Helper function used to determine if given message represents a cover message.
// It kinda seems like there must exist "prefix" or "starts_with" method for bytes
// or something, but I couldn't find anything
// r[impl NYM-REQ-00641]
pub fn is_cover(data: &[u8]) -> bool {
    if data.len() < COVER_MESSAGE_PAYLOAD.len() {
        return false;
    }

    for i in 0..COVER_MESSAGE_PAYLOAD.len() {
        if data[i] != COVER_MESSAGE_PAYLOAD[i] {
            return false;
        }
    }

    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::iter::repeat_n;

    #[test]
    fn dummy_pub_keys_generation() {
        dummy_pub_keys();
    }

    // r[verify NYM-REQ-00641]
    #[test]
    fn is_cover_works_for_identical_input() {
        assert!(is_cover(COVER_MESSAGE_PAYLOAD))
    }

    // r[verify NYM-REQ-00641]
    #[test]
    fn is_cover_works_for_longer_input() {
        let input: Vec<_> = COVER_MESSAGE_PAYLOAD
            .iter()
            .cloned()
            .chain(repeat_n(42, 100))
            .collect();
        assert!(is_cover(&input))
    }

    // r[verify NYM-REQ-00641]
    #[test]
    fn is_cover_returns_false_for_unrelated_input() {
        // make sure the length checks out
        let input: Vec<_> = COVER_MESSAGE_PAYLOAD.iter().map(|_| 42).collect();
        assert!(!is_cover(&input))
    }

    // r[verify NYM-REQ-00641]
    #[test]
    fn is_cover_returns_false_for_part_of_correct_input() {
        let input: Vec<_> = COVER_MESSAGE_PAYLOAD
            .iter()
            .cloned()
            .take(COVER_MESSAGE_PAYLOAD.len() - 1)
            .chain(std::iter::once(42))
            .collect();
        assert!(!is_cover(&input))
    }

    // r[verify NYM-REQ-00641]
    #[test]
    fn is_cover_returns_false_for_empty_input() {
        let empty = Vec::new();
        assert!(!is_cover(&empty))
    }
}
