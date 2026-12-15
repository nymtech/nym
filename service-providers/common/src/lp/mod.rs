// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! How a service provider embedded in a nym-node talks over the Lewes Protocol.
//!
//! A provider inside its node is not a client, and this is what it uses instead of one: a pipeline
//! pair that wraps what it sends and peels what arrives, exchanging sphinx with the node over
//! channels rather than a socket. What it replaces, eventually, is the whole mixnet
//! client a provider builds today - there is no session to establish, no gateway to register with,
//! no acknowledgements to track and no cover traffic to emit, because the peer is the same process.
//!
//! ```text
//! outbound   plaintext -> chunk -> reply SURB   -> frame (whole)  -> channel -> node
//! inbound    node -> channel -> peel final hop -> reassemble      -> plaintext + sender tag
//! ```
//!
//! One implementation, one instance per provider: the peel needs *that* provider's keys, the
//! reassembler holds *that* provider's half-finished messages and the reply SURB store the SURBs
//! *its* clients sent, so there is nothing here that three providers could usefully share an
//! instance of.

pub mod constants;
pub mod handler;

use std::sync::Arc;
use std::time::Instant;

use nym_client_core::client::lp::data::handler::pipeline::routing_security::{
    AnonymousReplyPreparer, SphinxPacketKind,
};
use nym_client_core::client::lp::message::LpMessage;
use nym_client_core::client::lp::reply_surbs::configs::ReplySurbConfigs;
use nym_client_core::client::lp::reply_surbs::store::SharedReplySurbStore;
use nym_client_core::client::topology_control::LpTopologyAccessor;
use nym_client_core::config::disk_persistence::CommonClientPaths;
use nym_crypto::asymmetric::x25519;
use nym_crypto::rng::{os_rng, OsRng};
use nym_lp_data::clients::traits::{Chunking, ClientWrappingPipeline};
use nym_mixnet_contract_common::EpochId;
use nym_pemstore::KeyPairPath;
use nym_task::ShutdownTracker;
use thiserror::Error;

use crate::embedded::EmbeddedLp;
use crate::lp::constants::REPLY_SURB_BYTE_CAP;
use crate::lp::handler::pipeline::{SpInboundPipeline, SpOutboundPipeline};
use crate::lp::handler::{ProviderLink, SpLpDataSetup};

/// Why a hosted provider's LP data plane did not start.
#[derive(Debug, Error)]
pub enum LpDataPlaneError {
    #[error("could not read the keys the LP pipelines peel with: {0}")]
    UnreadableKeys(#[from] std::io::Error),

    #[error("the node's LP view shows no epoch for the reply SURB store to start in")]
    NoEpoch,
}

/// Build a hosted provider's LP pipelines, start them, and hand back the provider's ends.
///
/// The LP counterpart of building a mixnet client from the host's transceiver. The pipelines are
/// built by the provider rather than by its host because the key the inbound half peels with is the
/// provider's own: on the LP path the provider is the final sphinx hop, so nothing else in the
/// process holds what opens that layer.
pub fn start_lp_data_plane(
    lp: EmbeddedLp,
    paths: &CommonClientPaths,
    shutdown: &ShutdownTracker,
    provider: &'static str,
) -> Result<ProviderLink, LpDataPlaneError> {
    let encryption_keys: x25519::KeyPair = nym_pemstore::load_keypair(&KeyPairPath::new(
        paths.keys.private_encryption_key().to_path_buf(),
        paths.keys.public_encryption_key().to_path_buf(),
    ))?;

    // the reply SURB store starts in the epoch the node's LP view shows; the node seeds that view
    // before it starts a provider, and with no epoch the provider does not start
    let epoch = lp
        .topology
        .current_epoch_id()
        .ok_or(LpDataPlaneError::NoEpoch)?;
    let (inbound, outbound) = build_pipelines(Arc::new(encryption_keys), lp.topology, epoch);

    let (plane, channels) = SpLpDataSetup::new(
        inbound,
        outbound,
        lp.from_node,
        lp.to_node,
        lp.inbound_workers,
    );
    plane.start_tasks(shutdown, provider);

    Ok(channels)
}

/// A provider's two pipelines over one reply SURB store, which starts in `epoch`: the inbound one
/// files the batches that arrive, the outbound one takes a SURB for each reply.
fn build_pipelines(
    encryption_keys: Arc<x25519::KeyPair>,
    topology: LpTopologyAccessor,
    epoch: EpochId,
) -> (SpInboundPipeline, SpOutboundPipeline<OsRng>) {
    // the outbound pipeline is built first: the reply SURB defaults follow from what it chunks a
    // batch at
    let outbound = SpOutboundPipeline::new(os_rng());

    // a provider is sent batches and never sends one; each travels in one forward packet, chunked as
    // this pipeline chunks
    let capacity = outbound.single_chunk_capacity(outbound.chunk_size(SphinxPacketKind::Forward));
    let reply_surb_configs = ReplySurbConfigs::new(
        LpMessage::max_surbs_in_one_chunk(capacity),
        REPLY_SURB_BYTE_CAP,
    );

    // filed into by the inbound workers, taken from by the outbound tick
    let reply_surb_store =
        SharedReplySurbStore::new(reply_surb_configs.store, epoch, Instant::now());
    let anonymous_reply_preparer = AnonymousReplyPreparer::new(
        reply_surb_store.clone(),
        reply_surb_configs.holding_queue,
        topology,
    );
    let inbound = SpInboundPipeline::new(encryption_keys, reply_surb_store);

    (
        inbound,
        outbound.with_anonymous_reply_preparer(anonymous_reply_preparer),
    )
}
