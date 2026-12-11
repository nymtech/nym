// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Sphinx from the node, plaintext to the provider.
//!
//! Everything the provider's inbound direction owns. Its counterpart is [`outbound`](super::outbound),
//! and what the two share is the reply SURB store: this direction files the batches that arrive,
//! the other takes a SURB for each reply.
//!
//! Unlike its counterpart there is no tick here, because nothing on the way in is scheduled: a
//! packet is peeled when it arrives and either completes a message or does not. A tick would be
//! ceremony over a channel receive.
//!
//! There is a pool, though, which the counterpart also has no use for. Peeling is the expensive
//! half - an x25519 operation and an AEAD open per packet - and packets are independent of one
//! another, so every worker pulls straight from the node's channel, each holding a clone of the
//! pipeline. What the clones share is the reassembler and the reply SURB store, each behind its own
//! lock, so whichever worker happens to receive a message's last fragment is the one that completes
//! it.

use std::time::Instant;

use nym_lp_data::clients::traits::ClientUnwrappingPipeline;
use nym_sphinx::receiver::ReconstructedMessage;
use nym_task::ShutdownTracker;
use tracing::{debug, warn};

use crate::embedded::ProviderInputReceiver;
use crate::lp::handler::pipeline::SpInboundPipeline;

pub(crate) struct SpInbound {
    /// The peeling threads, built but not yet spawned.
    workers: Vec<SpInboundWorker>,
}

impl SpInbound {
    pub(crate) fn new(
        pipeline: SpInboundPipeline,
        from_node: ProviderInputReceiver,
        to_provider: tokio::sync::mpsc::Sender<ReconstructedMessage>,
        worker_count: usize,
    ) -> Self {
        // a pool of none would leave the node writing into a channel nobody reads
        let workers = (0..worker_count.max(1))
            .map(|_| SpInboundWorker {
                pipeline: pipeline.clone(),
                from_node: from_node.clone(),
                to_provider: to_provider.clone(),
            })
            .collect();

        SpInbound { workers }
    }

    /// Spawn the pool.
    ///
    /// Blocking threads rather than async tasks: every one of them is doing sphinx work, which is
    /// synchronous and CPU-bound, and none belongs on the runtime's cooperative threads.
    pub(crate) fn start(self, shutdown_tracker: &ShutdownTracker) {
        for worker in self.workers {
            shutdown_tracker.spawn_blocking(move || worker.run());
        }
    }
}

/// One peeling thread.
struct SpInboundWorker {
    /// Where a sphinx layer addressed to this provider is peeled, and its fragments reassembled.
    ///
    /// A clone per worker; the reassembler inside is the shared part.
    pipeline: SpInboundPipeline,

    /// Sphinx packets the node has decided are for this provider, shared by every worker so a
    /// packet goes to whichever is free.
    from_node: ProviderInputReceiver,

    /// Where completed messages go, as plaintext with the sender tag they carried.
    to_provider: tokio::sync::mpsc::Sender<ReconstructedMessage>,
}

impl SpInboundWorker {
    /// Peel what the node sends until one end or the other goes away.
    ///
    /// Ends when the node drops its sender, which is how it says it is shutting down - there is no
    /// token to watch, because a blocking receive is what this thread does.
    fn run(mut self) {
        while let Ok(packet) = self.from_node.recv() {
            let unwrapped = match self.pipeline.unwrap(packet, Instant::now()) {
                Ok(unwrapped) => unwrapped,
                Err(err) => {
                    warn!("LP provider inbound: dropping a packet: {err}");
                    continue;
                }
            };

            // `None` is ordinary: cover traffic, a fragment that did not complete its message, or a
            // batch of reply SURBs, which the pipeline filed
            let Some(received) = unwrapped else {
                continue;
            };

            let message = ReconstructedMessage {
                message: received.data,
                sender_tag: received.sender_tag,
            };

            if self.to_provider.blocking_send(message).is_err() {
                debug!("LP provider inbound: the provider stopped listening");
                return;
            }
        }
    }
}
