// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! [`SphinxClient`] — simulated client using full Sphinx encryption.
//!
//! The wrapping pipeline applies chunking, Sphinx encryption (routing security),
//! and Poisson cover traffic obfuscation.  The unwrapping pipeline reconstructs
//! fragmented messages and filters out cover traffic.

use std::{sync::Arc, time::Instant};

use nym_lp_data::{
    AddressedTimedData, PipelineInput, PipelinePayload, TimedPayload,
    clients::traits::{
        Chunking, ClientUnwrappingPipeline, ClientWrappingPipeline, Obfuscation, Reliability,
        RoutingSecurity,
    },
    common::{
        helpers::{NoOpWireUnwrapper, NoOpWireWrapper},
        traits::{Framing, Transport, WireWrappingPipeline},
    },
};
use nym_sphinx::{
    Delay, SphinxPacketBuilder,
    chunking::{
        MIN_PADDING_OVERHEAD,
        fragment::{Fragment, unlinked_fragment_payload_max_len},
        reconstruction::MessageReconstructor,
    },
    message::{NymMessage, PaddedMessage},
};
use rand::rngs::StdRng;

use crate::{
    client::{
        AppMessage, BaseClient, ProcessingClient,
        sphinx::{poisson_cover_traffic::PoissonCoverTraffic, surb_acks::SurbAcksReliability},
    },
    helpers,
    packet::sphinx::{SimMixPacket, SurbAck},
    sim::env::SimEnv,
    topology::{
        TopologyClient,
        directory::{Directory, DirectoryClient, DirectoryNode},
    },
};

mod poisson_cover_traffic;
mod surb_acks;

/// A simulated client that injects packets into the mix network.
///
/// Packet type, frame type, and message marker are fixed to the `Sphinx*`
/// concrete types.
///
/// Transport and routing are handled by the embedded [`BaseClient`]; this
/// struct adds the outgoing queue and the wrapping/unwrapping pipelines.
pub type SphinxClient = BaseClient<SphinxProcessingClient, SimMixPacket, Vec<u8>>;

impl SphinxClient {
    /// Open both endpoints through `env` and return a new client.
    ///
    /// # Errors
    ///
    /// Returns an error if either endpoint cannot be opened.
    pub fn new(
        topology_client: TopologyClient,
        directory: Arc<Directory>,
        current_timestamp: Instant,
        env: &mut dyn SimEnv,
    ) -> anyhow::Result<Self> {
        let processing_client = SphinxProcessingClient {
            wrapper: SphinxClientWrappingPipeline {
                cover_traffic: PoissonCoverTraffic::new(
                    (&topology_client).into(),
                    directory.clone(),
                    current_timestamp,
                    env.rng(),
                ),
                reliability: SurbAcksReliability::new(
                    env.rng(),
                    (&topology_client).into(),
                    directory.clone(),
                ),
                directory,
                rng: env.rng(),
            },
            unwrapper: SphinxClientUnwrapping::default(),
        };
        BaseClient::new_base(&topology_client, processing_client, env)
    }
}

#[derive(Clone, Copy)]
pub struct SphinxInputOptions {
    /// Destination client
    dst: DirectoryClient,
    first_hop: DirectoryNode,
}

/// Bridges [`BaseClient`] to the Sphinx wrapping and unwrapping pipelines.
pub struct SphinxProcessingClient {
    wrapper: SphinxClientWrappingPipeline,
    unwrapper: SphinxClientUnwrapping,
}

impl ProcessingClient<SimMixPacket, Vec<u8>> for SphinxProcessingClient {
    fn process(
        &mut self,
        input: Option<AppMessage>,
        timestamp: Instant,
    ) -> Vec<AddressedTimedData<SimMixPacket>> {
        let input = match input {
            None => None,
            Some(AppMessage { dst, payload }) => {
                let first_hop = self
                    .wrapper
                    .directory
                    .random_next_hop(&mut self.wrapper.rng);

                let Some(&destination_client) = self.wrapper.directory.client(dst) else {
                    tracing::error!("Destination {dst} does not exist in the topology");
                    return Vec::new();
                };

                let input_options = SphinxInputOptions {
                    dst: destination_client,
                    first_hop,
                };
                Some(PipelineInput::new(payload, input_options, first_hop.addr))
            }
        };

        // SAFETY: this pipeline's transport is `Infallible`
        self.wrapper.process(input, timestamp).unwrap()
    }

    fn unwrap(&mut self, input: Vec<u8>, timestamp: Instant) -> anyhow::Result<Option<Vec<u8>>> {
        Ok(self.unwrapper.unwrap(input, timestamp)?)
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Concrete pipelines

/// Full wrapping pipeline for [`SphinxClient`].
///
/// Applies, in order: chunking (using standard Sphinx fragmentation), SURB-ACK
/// reliability prefix, Poisson cover traffic obfuscation, Sphinx onion
/// encryption, and a no-op wire wrapper (a Sphinx packet is already its own
/// wire unit).
pub struct SphinxClientWrappingPipeline {
    /// Poisson cover traffic generator providing the [`Obfuscation`] stage.
    cover_traffic: PoissonCoverTraffic,
    /// SURB-ACK reliability layer providing the [`Reliability`] stage.
    reliability: SurbAcksReliability,
    /// Shared routing table; used to sample the 3-hop Sphinx route in `encrypt`.
    directory: Arc<Directory>,
    /// RNG used for random route selection and Sphinx delay sampling.
    rng: StdRng,
}

impl Chunking<SphinxInputOptions> for SphinxClientWrappingPipeline {
    /// One fragment's payload less the plain message's type byte and the padding marker.
    fn single_chunk_capacity(&self, chunk_size: usize) -> usize {
        unlinked_fragment_payload_max_len(chunk_size) - 1 - MIN_PADDING_OVERHEAD
    }

    fn chunked(
        &mut self,
        input: PipelinePayload<SphinxInputOptions>,
        chunk_size: usize,
        timestamp: Instant,
    ) -> Vec<PipelinePayload<SphinxInputOptions>> {
        let input_data = input.data.data;

        // This is using standard sphinx chunking. Proper LP should use a different one
        let fragments = NymMessage::new_plain(input_data)
            .pad_to_full_packet_lengths(chunk_size)
            .split_into_fragments(&mut self.rng, chunk_size);

        fragments
            .into_iter()
            .map(|fragment| {
                PipelinePayload::new(timestamp, fragment.into_bytes(), input.options, input.dst)
            })
            .collect()
    }
}

impl Reliability<SphinxInputOptions> for SphinxClientWrappingPipeline {
    const OVERHEAD_SIZE: usize =
        <SurbAcksReliability as Reliability<SphinxInputOptions>>::OVERHEAD_SIZE;
    fn reliable_encode(
        &mut self,
        input: Option<PipelinePayload<SphinxInputOptions>>,
        timestamp: Instant,
    ) -> Vec<PipelinePayload<SphinxInputOptions>> {
        self.reliability.reliable_encode(input, timestamp)
    }
}

impl Obfuscation<SphinxInputOptions> for SphinxClientWrappingPipeline {
    fn obfuscate(
        &mut self,
        input: Option<PipelinePayload<SphinxInputOptions>>,
        timestamp: Instant,
    ) -> Vec<PipelinePayload<SphinxInputOptions>> {
        self.cover_traffic.obfuscate(input, timestamp)
    }
}

impl RoutingSecurity<SphinxInputOptions> for SphinxClientWrappingPipeline {
    type OverheadKind = ();

    fn overhead_kind(&self, _: &SphinxInputOptions) -> Self::OverheadKind {}

    fn overhead_size(&self, _: Self::OverheadKind) -> usize {
        nym_sphinx::HEADER_SIZE + nym_sphinx::PAYLOAD_OVERHEAD_SIZE
    }

    fn nb_frames(&self) -> usize {
        1
    }
    /// Wrap `input` in a Sphinx onion packet with a 3-hop route.
    ///
    /// The route is built by taking `input_options.next_hop` as the first hop
    /// and choosing two additional hops at random from the directory (repeats are
    /// allowed).  The final destination is the client identified by
    /// `input_options.dst`.  Per-hop delays are drawn from
    /// [`crate::helpers::exponential_delay`] around [`crate::helpers::MIX_DELAY_MEAN`].
    fn encrypt(
        &mut self,
        input: Option<PipelinePayload<SphinxInputOptions>>,
        _: Instant,
    ) -> Vec<PipelinePayload<SphinxInputOptions>> {
        let Some(input) = input else {
            return Vec::new();
        };

        let first_hop = input.options.first_hop.as_sphinx_node_socket();

        let route = std::iter::once(first_hop)
            .chain(
                self.directory
                    .random_route(2, &mut self.rng)
                    .iter()
                    .map(|n| n.as_sphinx_node_socket()),
            )
            .collect::<Vec<_>>();

        let destination = input.options.dst.as_sphinx_destination();

        let delays = (0..route.len())
            .map(|_| {
                let delay = helpers::exponential_delay(&mut self.rng, helpers::MIX_DELAY_MEAN);
                Delay::new_from_nanos(delay.as_nanos() as u64)
            })
            .collect::<Vec<_>>();

        // Useful payload size is packet size - transport overhead - framing overhead - routing overhead
        let plaintext_size =
            <Self as WireWrappingPipeline<SimMixPacket, SphinxInputOptions>>::packet_size(self)
                - <Self as Framing<SphinxInputOptions>>::OVERHEAD_SIZE
                - <Self as Transport<SimMixPacket>>::OVERHEAD_SIZE
                - self.overhead_size(());

        // Packet builder's size includes the payload overhead so we have to add it
        let packet_builder = SphinxPacketBuilder::new()
            .with_payload_size(plaintext_size + nym_sphinx::PAYLOAD_OVERHEAD_SIZE);

        // SAFETY : If the pipeline is built correctly, the packet building should not fail.
        // If it does, something is wrong with the code. If it crashes it's fine since it's a simulator anyway
        #[expect(clippy::unwrap_used)]
        let packet = packet_builder
            .build_packet(input.data.data, &route, &destination, &delays)
            .unwrap();

        vec![PipelinePayload::new(
            input.data.timestamp,
            packet.to_bytes(),
            input.options,
            input.dst,
        )]
    }
}

impl NoOpWireWrapper for SphinxClientWrappingPipeline {}

impl ClientWrappingPipeline<SimMixPacket, SphinxInputOptions> for SphinxClientWrappingPipeline {}
// ─────────────────────────────────────────────────────────────────────────────

/// Unwrapping pipeline for [`SphinxClient`].
///
/// Receives the raw final-hop payload (the last Sphinx layer has already been
/// stripped by the terminal mix node), recovers the plaintext, filters cover
/// traffic, and reassembles Sphinx fragments into complete messages.
#[derive(Default)]
pub struct SphinxClientUnwrapping {
    message_reconstructor: MessageReconstructor,
}

impl NoOpWireUnwrapper for SphinxClientUnwrapping {}

impl ClientUnwrappingPipeline<Vec<u8>, ()> for SphinxClientUnwrapping {
    type Output = Vec<u8>;

    fn process_unwrapped(&mut self, timed_plaintext: TimedPayload, _: ()) -> Option<Vec<u8>> {
        let plaintext = timed_plaintext.data;

        // Ditch cover traffic
        if nym_sphinx::cover::is_cover(&plaintext) {
            tracing::debug!("Received cover traffic packet");
            return None;
        }

        // TODO Route acks elsewhere HERE
        if SurbAck::is_surb_ack(&plaintext) {
            // SAFETY : casting slice of len 8 into array of len 8
            #[expect(clippy::unwrap_used)]
            let id = u64::from_le_bytes(plaintext[8..16].try_into().unwrap());
            tracing::debug!("Received a SURB_ACK for id : {id}");
            return None;
        }

        let fragment = Fragment::try_from_bytes(&plaintext)
            .inspect_err(|e| tracing::warn!("Failed to deserialize fragment : {e}"))
            .ok()?;

        if let Some(reconstructed_message) =
            self.message_reconstructor.insert_new_fragment(fragment)
        {
            let message = PaddedMessage::from(reconstructed_message.0)
                .remove_padding()
                .inspect_err(|e| tracing::warn!("Failed to remove padding : {e}"))
                .ok()?;
            Some(message.into_inner_data())
        } else {
            None
        }
    }
}
