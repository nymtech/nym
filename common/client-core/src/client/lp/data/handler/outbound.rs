// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Messages from the client, packets onto the wire.
//!
//! Everything the client's outbound direction owns: one pipeline, run on the tick with every stage
//! for every message. Its counterpart is [`inbound`](super::inbound); the two share the tick that
//! drives them and state behind handles (the sessions, and the reply SURB controller, through which
//! inbound files batches and recovers replies and outbound takes SURBs and records its
//! conversations) - retiring either is deleting its file and its field.

use std::net::SocketAddr;
use std::time::Instant;

use nym_crypto::rng::OsRng;
use nym_lp_data::AddressedTimedData;
use nym_lp_data::PipelineInput;
use nym_lp_data::clients::traits::ClientWrappingPipeline;
use nym_lp_data::packet::EncryptedLpPacket;
use tokio::sync::mpsc::error::TrySendError;
use tracing::{debug, warn};

use super::pipeline::LpOutboundPipeline;
use crate::client::lp::constants::MESSAGES_PER_OUTBOUND_TICK;
use crate::client::lp::data::input::{LpOutboundMessage, LpOutboundMessageReceiver, LpSendTo};
use crate::client::lp::data::shared::SharedLpDataState;
use crate::client::lp::message::LpMessage;
use crate::client::lp::reply_surbs::supply::BatchOrder;
use crate::client::lp::stages::payload_framing::LpOutboundOptions;
use nym_sphinx::addressing::nodes::NodeIdentity;

/// Takes what the client wants to send to packets on the wire, released when they are due.
pub(crate) struct ClientOutbound {
    /// Messages the client has handed to the LP path.
    input_rx: LpOutboundMessageReceiver,

    /// Where every message, to a recipient or to a sender tag, is chunked, sphinx-wrapped, framed
    /// and encrypted, and where a reply's chunk waits for a SURB.
    pipeline: LpOutboundPipeline<OsRng>,

    /// What both directions share; this side reads the sessions, makes the reply SURB controller's
    /// call per tick and has it give a conversation's data its sender tag.
    shared_state: SharedLpDataState,

    /// The gateway a message leaves through when it names none: the one this client's address
    /// names.
    ///
    /// Named by identity rather than address so that a message arriving before there is a session
    /// still says which gateway it was for.
    main_gateway: NodeIdentity,

    /// Prepared packets waiting for their release time.
    packet_buffer: Vec<AddressedTimedData<EncryptedLpPacket>>,

    /// Where released packets go to be written to the socket.
    output_tx: tokio::sync::mpsc::Sender<(EncryptedLpPacket, SocketAddr)>,

    /// Where the batches the reply SURB controller orders go to the builder. The only sending end:
    /// once this handler is gone the queue closes, which is what stops the builder.
    order_tx: crossbeam_channel::Sender<BatchOrder>,
}

impl ClientOutbound {
    pub(crate) fn new(
        pipeline: LpOutboundPipeline<OsRng>,
        input_rx: LpOutboundMessageReceiver,
        output_tx: tokio::sync::mpsc::Sender<(EncryptedLpPacket, SocketAddr)>,
        order_tx: crossbeam_channel::Sender<BatchOrder>,
        shared_state: SharedLpDataState,
        main_gateway: NodeIdentity,
    ) -> Self {
        ClientOutbound {
            input_rx,
            pipeline,
            shared_state,
            main_gateway,
            packet_buffer: Vec::new(),
            output_tx,
            order_tx,
        }
    }

    /// One turn of this direction: have the reply SURB controller follow the epoch and order
    /// batches, take what is waiting, wrap it, release what is due.
    pub(crate) fn tick(&mut self, now: Instant) {
        // 1. the reply SURB controller's one call per tick: both sides follow the epoch, and the
        // batches the supply orders are queued for the builder; one dropped on a full queue stays
        // in its conversation's count until a later status or a silence push repairs it
        for order in self.shared_state.reply_surb_controller().tick(now) {
            if self.order_tx.try_send(order).is_err() {
                debug!("dropping a reply SURB batch order: the builder's queue is full");
            }
        }

        // 2. take what is waiting before wrapping any: at most as many messages as the channel
        // holds, one, so a sender refilling it meanwhile waits for the next tick
        let messages = self.collect_waiting(now);

        // 3. wrap each, or run the pipeline once with none, so held replies whose SURBs have since
        // arrived, and batches since finished, still go out
        self.wrap_messages(messages, now);

        // 4. send every buffered packet whose time has come
        self.release_due_packets(now);
    }

    /// At most [`MESSAGES_PER_OUTBOUND_TICK`] waiting messages, as the pipeline takes them.
    fn collect_waiting(&mut self, now: Instant) -> Vec<PipelineInput<LpOutboundOptions>> {
        let mut messages = Vec::new();

        for _ in 0..MESSAGES_PER_OUTBOUND_TICK {
            let Ok(message) = self.input_rx.try_recv() else {
                break;
            };
            // taken either way: holding messages back for a gateway we cannot reach would fill the
            // channel and stall every sender behind it, silently
            let Some(address) = self.gateway_address(message.gateway) else {
                continue;
            };
            messages.push(self.pipeline_input(message, address, now));
        }

        messages
    }

    /// `message` as the pipeline takes it, addressed to `gateway`: data in a conversation goes out
    /// with the sender tag the controller keeps for it, the first starting the conversation.
    fn pipeline_input(
        &mut self,
        message: LpOutboundMessage,
        gateway: SocketAddr,
        now: Instant,
    ) -> PipelineInput<LpOutboundOptions> {
        let destination = message.to.destination();
        let lp_message = match message.to {
            LpSendTo::Conversation(recipient) => LpMessage::Conversation {
                sender_tag: self
                    .shared_state
                    .reply_surb_controller()
                    .record_data_sent(recipient, now),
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

    /// Wrap this tick's messages; with none, still run the pipeline, so what it holds or has been
    /// handed goes out.
    fn wrap_messages(&mut self, messages: Vec<PipelineInput<LpOutboundOptions>>, now: Instant) {
        if messages.is_empty() {
            self.wrap(None, now);
        }
        for message in messages {
            self.wrap(Some(message), now);
        }
    }

    /// Run one message, or none, through the pipeline, keeping what comes out for release.
    fn wrap(&mut self, input: Option<PipelineInput<LpOutboundOptions>>, now: Instant) {
        match self.pipeline.process(input, now) {
            Ok(packets) => self.packet_buffer.extend(packets),
            Err(err) => warn!("LP outbound: error preparing a message: {err}"),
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
