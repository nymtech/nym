// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Messages from the client, packets onto the wire.
//!
//! Everything the client's outbound direction owns. Its counterpart is
//! [`inbound`](super::inbound); the two share the tick that drives them and state behind handles
//! (the sessions; the reply SURBs held for sender tags, which inbound files and outbound takes; the
//! recovery material of the SURBs this client sends, which outbound enters and inbound takes) -
//! retiring either is deleting its file and its field.

use std::net::SocketAddr;
use std::time::Instant;

use nym_crypto::rng::OsRng;
use nym_lp_data::clients::traits::ClientWrappingPipeline;
use nym_lp_data::packet::EncryptedLpPacket;
use nym_lp_data::{AddressedTimedData, PipelineInput, PipelinePayload};
use nym_task::ShutdownTracker;
use tokio::sync::mpsc::error::TrySendError;
use tracing::warn;

use super::pipeline::outbound::LpDestination;
use super::pipeline::{LpOutboundOptions, LpOutboundPipeline};
use super::worker_pool::{Worker, WorkerPool};
use crate::client::lp::LpDataHandlerError;
use crate::client::lp::data::input::{LpOutboundMessage, LpOutboundMessageReceiver, LpSendTo};
use crate::client::lp::data::shared::SharedLpDataState;
use crate::client::lp::message::LpMessage;
use crate::client::lp::reply_surbs::supply::{BatchOrder, ReplySurbSupply};
use nym_sphinx::addressing::nodes::NodeIdentity;

/// The packets one job became, each with the time it may go out.
type OutboundOutput = Result<Vec<AddressedTimedData<EncryptedLpPacket>>, LpDataHandlerError>;

/// What the outbound pool's workers are handed, each stamped with the tick that handed it over.
pub(crate) enum OutboundJob {
    /// A message to a recipient.
    Message(PipelinePayload<LpOutboundOptions>),

    /// A batch the tick ordered, addressed to the gateway it leaves through.
    SurbBatch(AddressedTimedData<BatchOrder>),
}

/// Takes what the client wants to send to packets on the wire, released when they are due.
pub(crate) struct ClientOutbound {
    /// Messages the client has handed to the LP path.
    input_rx: LpOutboundMessageReceiver,

    /// Where a message to a recipient is chunked, sphinx-wrapped, framed and encrypted, and where a
    /// batch has its SURBs built and then goes the same way, taken ahead of messages.
    pool: WorkerPool<OutboundJob, OutboundOutput>,

    /// Where a reply to a sender tag is chunked, given a SURB, framed and encrypted.
    ///
    /// Run on the tick rather than in the pool: a chunk can wait in it for a SURB, and only a
    /// pipeline called on every tick releases it.
    pipeline: LpOutboundPipeline<OsRng>,

    /// What both directions share; this side reads the sessions and drops expired recovery
    /// material.
    shared_state: SharedLpDataState,

    /// The reply SURBs this client supplies to the recipients it is in conversation with: it learns
    /// the epoch from each tick, orders the batches each tick sends, and gives a conversation's data
    /// its sender tag.
    supply: ReplySurbSupply,

    /// The gateway a message leaves through when it names none, and every batch: the one this
    /// client's address names.
    ///
    /// Named by identity rather than address so that a message arriving before there is a session
    /// still says which gateway it was for.
    main_gateway: NodeIdentity,

    /// Prepared packets waiting for their release time.
    packet_buffer: Vec<AddressedTimedData<EncryptedLpPacket>>,

    /// Where released packets go to be written to the socket.
    output_tx: tokio::sync::mpsc::Sender<(EncryptedLpPacket, SocketAddr)>,
}

impl ClientOutbound {
    pub(crate) fn new(
        pipeline: LpOutboundPipeline<OsRng>,
        input_rx: LpOutboundMessageReceiver,
        output_tx: tokio::sync::mpsc::Sender<(EncryptedLpPacket, SocketAddr)>,
        shared_state: SharedLpDataState,
        supply: ReplySurbSupply,
        worker_count: usize,
        shutdown_tracker: &ShutdownTracker,
    ) -> Self {
        // the pool clones it per worker, each drawing its routes independently; a clone holds no
        // preparer, so no reply to a sender tag can wait in a worker
        let pool = WorkerPool::spawn("outbound", worker_count, pipeline.clone(), shutdown_tracker);

        ClientOutbound {
            input_rx,
            pool,
            main_gateway: pipeline.self_address().gateway(),
            pipeline,
            shared_state,
            supply,
            packet_buffer: Vec::new(),
            output_tx,
        }
    }

    pub(crate) fn worker_count(&self) -> usize {
        self.pool.len()
    }

    /// One turn of this direction: collect what is prepared, follow the epoch, queue the batches the
    /// supply orders, hand on what is waiting, wrap the replies, release what is due.
    pub(crate) fn tick(&mut self, now: Instant) {
        // 1. keep the packets the workers have finished, each against the time it may go out
        self.buffer_prepared();

        // 2. tell the supply the epoch the topology shows; a new one restarts every conversation's
        // level and schedules its top-up
        self.update_known_epoch(now);

        // 3. drop the recovery material of epochs whose replies can no longer arrive (work only
        // once an epoch)
        self.drop_expired_recoveries(now);

        // 4. queue the batches the supply orders, which the workers take ahead of any message
        self.dispatch_surb_batches(now);

        // 5. hand every waiting message to a recipient to the workers, keeping the replies to
        // sender tags for this tick
        let replies = self.dispatch_waiting(now);

        // 6. wrap those replies on this tick's own pipeline, or run it with none, so held replies
        // whose SURBs have since arrived go out
        self.wrap_replies(replies, now);

        // 7. send every buffered packet whose time has come
        self.release_due_packets(now);
    }

    /// Buffer what the workers have prepared, against its release time.
    fn buffer_prepared(&mut self) {
        for prepared in self.pool.drain() {
            match prepared {
                Ok(packets) => self.packet_buffer.extend(packets),
                Err(err) => warn!("LP outbound worker: error preparing a message: {err}"),
            }
        }
    }

    /// Tell the supply the epoch the topology shows; a tick that finds the view empty tells it
    /// nothing, and it keeps the epoch it knows.
    fn update_known_epoch(&mut self, now: Instant) {
        if let Some(epoch) = self.pipeline.current_epoch() {
            self.supply.update_known_epoch(epoch, now, &mut rand::rng());
        }
    }

    /// Drop the recovery material of the epochs whose replies can no longer arrive.
    fn drop_expired_recoveries(&self, now: Instant) {
        self.shared_state
            .reply_surb_recovery_store()
            .drop_expired(self.supply.first_recoverable_epoch(now));
    }

    /// Queue the SURB batches the supply orders on this tick, each addressed to the main gateway and
    /// taken by the workers ahead of any message.
    fn dispatch_surb_batches(&mut self, now: Instant) {
        let orders = self.supply.issue_batches(now);
        if orders.is_empty() {
            return;
        }

        // a dropped batch stays in its conversation's count until a later status or a silence push
        // repairs it
        let Some(address) = self.gateway_address(None) else {
            return;
        };

        for order in orders {
            self.pool.dispatch_high_priority(OutboundJob::SurbBatch(
                AddressedTimedData::new_addressed(now, order, address),
            ));
        }
    }

    /// Hand every waiting message to a recipient to a worker, stamped with this tick, and return
    /// the replies to sender tags, which this tick wraps itself.
    ///
    /// The stamp is put on here because a sender knows its message but not the clock this loop runs
    /// on, and the workers need one: a job crosses a thread boundary, so it carries its own time.
    fn dispatch_waiting(&mut self, now: Instant) -> Vec<PipelineInput<LpOutboundOptions>> {
        let mut replies = Vec::new();

        // drained either way: holding messages back for a gateway we cannot reach would fill the
        // channel and stall every sender behind it, silently
        while let Ok(message) = self.input_rx.try_recv() {
            let Some(address) = self.gateway_address(message.gateway) else {
                continue;
            };

            let input = self.pipeline_input(message, address, now);
            match input.options.destination {
                LpDestination::Recipient(_) => self
                    .pool
                    .dispatch_normal_priority(OutboundJob::Message(input.into_payload(now))),
                LpDestination::SenderTag(_) => replies.push(input),
            }
        }

        replies
    }

    /// `message` as the pipeline takes it, addressed to `gateway`: data in a conversation goes out
    /// with the sender tag the supply keeps for it, the first starting the conversation.
    fn pipeline_input(
        &mut self,
        message: LpOutboundMessage,
        gateway: SocketAddr,
        now: Instant,
    ) -> PipelineInput<LpOutboundOptions> {
        let destination = message.to.destination();
        let lp_message = match message.to {
            LpSendTo::Conversation(recipient) => LpMessage::Conversation {
                sender_tag: self.supply.record_data_sent(recipient, now),
                data: message.data,
            },
            // a reply is plain data too: whoever reads it knows whose it is by the SURB it came
            // through
            LpSendTo::Recipient(_) | LpSendTo::SenderTag(_) => LpMessage::Plain(message.data),
        };

        PipelineInput::new(
            lp_message.into_bytes(),
            LpOutboundOptions { destination },
            gateway,
        )
    }

    /// Where `gateway` answers, or the main gateway when it names none; from there down the
    /// pipeline deals only in addresses.
    ///
    /// `None` when this client holds no session with it: what was for it is then dropped rather
    /// than queued or dialled for, since nothing here asks for a session, so it would have nothing
    /// to wait for.
    fn gateway_address(&self, gateway: Option<NodeIdentity>) -> Option<SocketAddr> {
        let gateway = gateway.unwrap_or(self.main_gateway);
        let address = self.shared_state.sessions().data_address(gateway);
        if address.is_none() {
            warn!("LP outbound: no session with gateway {gateway}");
        }
        address
    }

    /// Wrap this tick's replies to sender tags; with none, still run the pipeline, so the replies
    /// it holds go out once their SURBs have arrived.
    fn wrap_replies(&mut self, replies: Vec<PipelineInput<LpOutboundOptions>>, now: Instant) {
        if replies.is_empty() {
            self.wrap(None, now);
        }
        for reply in replies {
            self.wrap(Some(reply), now);
        }
    }

    /// Run one reply, or none, through this tick's pipeline, keeping what comes out for release.
    fn wrap(&mut self, input: Option<PipelineInput<LpOutboundOptions>>, now: Instant) {
        match self.pipeline.process(input, now) {
            Ok(packets) => self.packet_buffer.extend(packets),
            Err(err) => warn!("LP outbound: error preparing a reply: {err}"),
        }
    }

    /// Hand over packets whose release time has come.
    ///
    /// Deliberately a channel and a non-blocking send: the socket write belongs off the tick loop,
    /// which runs every millisecond and must not wait on the network.
    fn release_due_packets(&mut self, now: Instant) {
        if self.packet_buffer.is_empty() {
            return;
        }

        // `Vec::extract_if` would say this better but is newer than our MSRV
        let (due, waiting) = self
            .packet_buffer
            .drain(..)
            .partition(|p| p.data.timestamp <= now);
        self.packet_buffer = waiting;

        for pkt in due {
            if let Err(err) = self.output_tx.try_send((pkt.data.data, pkt.dst)) {
                match err {
                    TrySendError::Full(_) => {
                        // lost for good: a dropped reply has already spent its SURB, so its message
                        // never completes; nothing short of backpressure or reliability, neither of
                        // which LP has yet, can prevent that
                        warn!(
                            "LP data handler: packet sending buffer is full, the client might be overloaded"
                        );
                    }
                    TrySendError::Closed(_) => break,
                }
            }
        }
    }
}

/// One job, the whole way: a message is chunked, sphinx-wrapped, framed and encrypted; a batch has
/// its SURBs built first and then goes the same way.
impl Worker for LpOutboundPipeline<OsRng> {
    type I = OutboundJob;
    type O = OutboundOutput;

    fn handle(&mut self, job: Self::I) -> Self::O {
        match job {
            OutboundJob::Message(message) => self.process(
                Some(PipelineInput::new(
                    message.data.data,
                    message.options,
                    message.dst,
                )),
                message.data.timestamp,
            ),
            OutboundJob::SurbBatch(order) => self.process_batch_order(order),
        }
    }
}
