// Copyright 2021-2023 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use self::sending_delay_controller::SendingDelayController;
use crate::client::mix_traffic::BatchMixMessageSender;
use crate::client::real_messages_control::acknowledgement_control::SentPacketNotificationSender;
use crate::client::topology_control::TopologyAccessor;
use crate::client::transmission_buffer::TransmissionBuffer;
use crate::config;
use futures::task::{Context, Poll};
use futures::{Future, Stream, StreamExt};
use nym_sphinx::acknowledgements::AckKey;
use nym_sphinx::addressing::clients::Recipient;
use nym_sphinx::chunking::fragment::FragmentIdentifier;
use nym_sphinx::cover::{CoverType, generate_cover_packet};
use nym_sphinx::forwarding::packet::MixPacket;
use nym_sphinx::params::PacketSize;
use nym_sphinx::preparer::PreparedFragment;
use nym_sphinx::utils::sample_poisson_duration;
use nym_statistics_common::clients::{ClientStatsSender, packet_statistics::PacketStatisticsEvent};
use nym_task::ShutdownToken;
use nym_task::connections::{
    ConnectionCommand, ConnectionCommandReceiver, ConnectionId, LaneQueueLengths, TransmissionLane,
};
use rand::{CryptoRng, Rng, RngExt};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use tracing::*;

#[cfg(not(target_arch = "wasm32"))]
use tokio::time::{Sleep, sleep};

// use nym_wasm_utils::console_log;
#[cfg(target_arch = "wasm32")]
use wasmtimer::tokio::{Sleep, sleep};
mod sending_delay_controller;

/// Configurable parameters of the `OutQueueControl`
pub(crate) struct Config {
    /// Key used to encrypt and decrypt content of an ACK packet.
    ack_key: Arc<AckKey>,

    /// Represents full address of this client.
    our_full_destination: Recipient,

    /// Average delay an acknowledgement packet is going to get delay at a single mixnode.
    average_ack_delay: Duration,

    /// Defines all configuration options related to this traffic stream.
    traffic: config::Traffic,

    /// Specifies the ratio of `primary_packet_size` to `secondary_packet_size` used in cover traffic.
    /// Only applicable if `secondary_packet_size` is enabled.
    cover_traffic_primary_size_ratio: f64,
}

impl Config {
    pub(crate) fn new(
        ack_key: Arc<AckKey>,
        our_full_destination: Recipient,
        average_ack_delay: Duration,
        traffic: config::Traffic,
        cover_traffic_primary_size_ratio: f64,
    ) -> Self {
        Config {
            ack_key,
            our_full_destination,
            average_ack_delay,
            traffic,
            cover_traffic_primary_size_ratio,
        }
    }
}

pub(crate) struct OutQueueControl<R>
where
    R: CryptoRng + Rng,
{
    /// Configurable parameters of the `ActionController`
    config: Config,

    /// Channel used for notifying of a real packet being sent out. Used to start up retransmission timer.
    sent_notifier: SentPacketNotificationSender,

    /// Internal state, determined by `average_message_sending_delay`,
    /// used to keep track of when a next packet should be sent out.
    next_delay: Option<Pin<Box<Sleep>>>,

    // To make sure we don't overload the mix_tx channel, we limit the rate we are pushing
    // messages.
    sending_delay_controller: SendingDelayController,

    /// Channel used for sending prepared packets to `MixTrafficController` that sends them
    /// out to the network without any further delays.
    mix_tx: BatchMixMessageSender,

    /// Channel used for receiving real, prepared, messages that must be first sufficiently delayed
    /// before being sent out into the network.
    real_receiver: BatchRealMessageReceiver,

    /// Instance of a cryptographically secure random number generator.
    rng: R,

    /// Accessor to the common instance of network topology.
    topology_access: TopologyAccessor,

    /// Buffer containing all incoming real messages keyed by transmission lane, that we will send
    /// out to the mixnet.
    transmission_buffer: TransmissionBuffer<RealMessage>,

    /// Incoming channel for being notified of closed connections, so that we can close lanes
    /// corresponding to connections. To avoid sending traffic unnecessary
    client_connection_rx: ConnectionCommandReceiver,

    /// Report queue lengths so that upstream can backoff sending data, and keep connections open.
    lane_queue_lengths: LaneQueueLengths,

    /// Channel used for sending metrics events (specifically `PacketStatistics` events) to the metrics tracker.
    stats_tx: ClientStatsSender,

    shutdown_token: ShutdownToken,
}

#[derive(Debug)]
pub(crate) struct RealMessage {
    mix_packet: MixPacket,
    fragment_id: Option<FragmentIdentifier>,
    // TODO: add info about it being constructed with reply-surb
}

impl From<PreparedFragment> for RealMessage {
    fn from(fragment: PreparedFragment) -> Self {
        RealMessage {
            mix_packet: fragment.mix_packet,
            fragment_id: Some(fragment.fragment_identifier),
        }
    }
}

impl RealMessage {
    pub(crate) fn packet_size(&self) -> usize {
        self.mix_packet.packet().len()
    }

    pub(crate) fn new(mix_packet: MixPacket, fragment_id: Option<FragmentIdentifier>) -> Self {
        RealMessage {
            mix_packet,
            fragment_id,
        }
    }
}

// messages are already prepared, etc. the real point of it is to forward it to mix_traffic
// after sufficient delay
pub(crate) type BatchRealMessageSender =
    tokio::sync::mpsc::Sender<(Vec<RealMessage>, TransmissionLane)>;
type BatchRealMessageReceiver = tokio::sync::mpsc::Receiver<(Vec<RealMessage>, TransmissionLane)>;

pub(crate) enum StreamMessage {
    Cover,
    Real(Box<RealMessage>),
}

impl<R> OutQueueControl<R>
where
    R: CryptoRng + Rng + Unpin,
{
    // at this point I'm not entirely sure how to deal with this warning without
    // some considerable refactoring
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        config: Config,
        rng: R,
        sent_notifier: SentPacketNotificationSender,
        mix_tx: BatchMixMessageSender,
        real_receiver: BatchRealMessageReceiver,
        topology_access: TopologyAccessor,
        lane_queue_lengths: LaneQueueLengths,
        client_connection_rx: ConnectionCommandReceiver,
        stats_tx: ClientStatsSender,
        shutdown_token: ShutdownToken,
    ) -> Self {
        OutQueueControl {
            config,
            sent_notifier,
            next_delay: None,
            sending_delay_controller: Default::default(),
            mix_tx,
            real_receiver,
            rng,
            topology_access,
            transmission_buffer: TransmissionBuffer::new(),
            client_connection_rx,
            lane_queue_lengths,
            stats_tx,
            shutdown_token,
        }
    }

    fn sent_notify(&self, frag_id: FragmentIdentifier) {
        // well technically the message was not sent just yet, but now it's up to internal
        // queues and client load rather than the required delay. So realistically we can treat
        // whatever is about to happen as negligible additional delay.
        trace!("{frag_id} is about to get sent to the mixnet");
        if let Err(err) = self.sent_notifier.unbounded_send(frag_id) {
            error!("Failed to notify about sent message: {err}");
        }
    }

    fn loop_cover_message_size(&mut self) -> PacketSize {
        let Some(secondary_packet_size) = self.config.traffic.secondary_packet_size else {
            return self.config.traffic.primary_packet_size;
        };

        let use_primary = self
            .rng
            .random_bool(self.config.cover_traffic_primary_size_ratio);

        if use_primary {
            self.config.traffic.primary_packet_size
        } else {
            secondary_packet_size
        }
    }

    // r[impl NYM-REQ-00602]
    // r[impl NYM-REQ-00607]
    async fn on_message(&mut self, next_message: StreamMessage) {
        trace!("created new message");

        let (next_message, fragment_id, packet_size) = match next_message {
            StreamMessage::Cover => {
                let cover_traffic_packet_size = self.loop_cover_message_size();
                trace!(
                    "the next cover message will be put in a {cover_traffic_packet_size} packet"
                );

                // the ack is sent back to ourselves (and then ignored)
                let topology = match self.topology_access.try_get_valid_topology(
                    &self.config.our_full_destination,
                    Some(&self.config.our_full_destination),
                ) {
                    Ok(topology) => topology,
                    Err(err) => {
                        warn!(
                            "We're not going to send any cover message this time, as the current topology seem to be invalid - {err}"
                        );
                        return;
                    }
                };

                // SAFETY: our topology must be valid at this point
                #[allow(clippy::expect_used)]
                (
                    generate_cover_packet(
                        &mut self.rng,
                        &topology,
                        &self.config.ack_key,
                        &self.config.our_full_destination,
                        self.config.average_ack_delay,
                        self.config.traffic.average_packet_delay,
                        cover_traffic_packet_size,
                        self.config.traffic.packet_type,
                        CoverType::Drop,
                    )
                    .expect("Somehow failed to generate a cover message with a valid topology"),
                    None,
                    cover_traffic_packet_size.size(),
                )
            }
            StreamMessage::Real(real_message) => {
                let packet_size = real_message.packet_size();
                (
                    real_message.mix_packet,
                    real_message.fragment_id,
                    packet_size,
                )
            }
        };

        let sending_res = tokio::select! {
            biased;
            _ = self.shutdown_token.cancelled() => {
                trace!("received shutdown signal while attempting to send mix message");
                return
            }
            sending_res = self.mix_tx.send(vec![next_message]) => {
                sending_res
            }
        };

        match sending_res {
            Err(_) => {
                if !self.shutdown_token.is_cancelled() {
                    tracing::error!(
                        "failed to send mixnet packet due to closed channel (outside of shutdown!)"
                    );
                }
                // Early return to avoid further processing when channel is closed
                return;
            }
            Ok(_) => {
                let event = if fragment_id.is_some() {
                    PacketStatisticsEvent::RealPacketSent(packet_size)
                } else {
                    PacketStatisticsEvent::CoverPacketSent(packet_size)
                };
                self.stats_tx.report(event.into());
            }
        }

        // notify ack controller about sending our message only after we actually managed to push it
        // through the channel
        if let Some(fragment_id) = fragment_id {
            self.sent_notify(fragment_id);
        }

        // In addition to closing connections on receiving messages throught client_connection_rx,
        // also close connections when sufficiently stale.
        self.transmission_buffer.prune_stale_connections();

        // JS: Not entirely sure why or how it fixes stuff, but without the yield call,
        // the UnboundedReceiver [of mix_rx] will not get a chance to read anything
        // JS2: Basically it was the case that with high enough rate, the stream had already a next value
        // ready and hence was immediately re-scheduled causing other tasks to be starved;
        // yield makes it go back the scheduling queue regardless of its value availability

        #[cfg(not(target_arch = "wasm32"))]
        {
            tokio::task::yield_now().await;
        }

        #[cfg(target_arch = "wasm32")]
        {
            tokio_with_wasm::task::yield_now().await;
        }
    }

    fn on_close_connection(&mut self, connection_id: ConnectionId) {
        tracing::debug!("Removing lane for connection: {connection_id}");
        self.transmission_buffer
            .remove(&TransmissionLane::ConnectionId(connection_id));
    }

    // r[impl NYM-REQ-00607]
    fn current_average_message_sending_delay(&self) -> Duration {
        self.config.traffic.message_sending_average_delay
            * self.sending_delay_controller.current_multiplier()
    }

    // r[impl NYM-REQ-00607]
    fn adjust_current_average_message_sending_delay(&mut self) {
        let used_slots = self.mix_tx.max_capacity() - self.mix_tx.capacity();
        tracing::trace!(
            "used_slots: {used_slots}, current_multiplier: {}",
            self.sending_delay_controller.current_multiplier()
        );

        if self
            .sending_delay_controller
            .is_backpressure_currently_detected(used_slots)
        {
            tracing::trace!("Backpressure detected");
            self.sending_delay_controller.record_backpressure_detected();
        }

        // If the buffer is running out, slow down the sending rate by increasing the delay
        // multiplier.
        if self.mix_tx.capacity() == 0
            && self.sending_delay_controller.not_increased_delay_recently()
        {
            self.sending_delay_controller.increase_delay_multiplier();
        }

        // If it looks like we are sending reliably, increase the sending rate by decreasing the
        // sending delay multiplier.
        if !self
            .sending_delay_controller
            .was_backpressure_detected_recently()
            && self.sending_delay_controller.not_decreased_delay_recently()
        {
            self.sending_delay_controller.decrease_delay_multiplier();
        }

        // Keep track of multiplier changes, and log if necessary.
        self.sending_delay_controller.record_delay_multiplier();
    }

    fn pop_next_message(&mut self) -> Option<RealMessage> {
        // Pop the next message from the transmission buffer
        let (lane, real_next) = self
            .transmission_buffer
            .pop_next_message_at_random(&mut self.rng)?;

        // Update the published queue length
        let lane_length = self.transmission_buffer.lane_length(&lane);
        self.lane_queue_lengths.set(&lane, lane_length);

        // This is the last step in the pipeline where we know the type of the message, so
        // lets count the number of retransmissions and reply surb messages sent here.
        let stat_event = match lane {
            TransmissionLane::General => None,
            TransmissionLane::ConnectionId(_) => None,
            TransmissionLane::ReplySurbRequest => {
                Some(PacketStatisticsEvent::ReplySurbRequestQueued)
            }
            TransmissionLane::AdditionalReplySurbs => {
                Some(PacketStatisticsEvent::AdditionalReplySurbRequestQueued)
            }
            TransmissionLane::Retransmission => Some(PacketStatisticsEvent::RetransmissionQueued),
        };
        if let Some(stat_event) = stat_event {
            self.stats_tx.report(stat_event.into());
        }
        // To avoid comparing apples to oranges when presenting the fraction of packets that are
        // retransmissions, we also need to keep track to the total number of real messages queued,
        // even though we also track the actual number of messages sent later in the pipeline.
        self.stats_tx
            .report(PacketStatisticsEvent::RealPacketQueued.into());

        Some(real_next)
    }

    // r[impl NYM-REQ-00602]
    fn poll_poisson(&mut self, cx: &mut Context<'_>) -> Poll<Option<StreamMessage>> {
        // The average delay could change depending on if backpressure in the downstream channel
        // (mix_tx) was detected.
        self.adjust_current_average_message_sending_delay();
        let avg_delay = self.current_average_message_sending_delay();

        // Start by checking if we have any incoming messages about closed connections
        // NOTE: this feels a bit iffy, the `OutQueueControl` is getting ripe for a rewrite to
        // something simpler.
        if let Poll::Ready(Some(id)) = Pin::new(&mut self.client_connection_rx).poll_next(cx) {
            match id {
                ConnectionCommand::Close(id) => self.on_close_connection(id),
            }
        }

        if let Some(next_delay) = &mut self.next_delay {
            // it is not yet time to return a message
            if next_delay.as_mut().poll(cx).is_pending() {
                return Poll::Pending;
            };

            // we know it's time to send a message, so let's prepare delay for the next one
            // Get the `now` by looking at the current `delay` deadline
            let next_poisson_delay = sample_poisson_duration(&mut self.rng, avg_delay);

            // The next interval value is `next_poisson_delay` after the one that just
            // yielded.
            let now = next_delay.deadline();
            let next = now + next_poisson_delay;
            next_delay.as_mut().reset(next);

            // On every iteration we get new messages from upstream. Given that these come bunched
            // in `Vec`, this ensures that on average we will fetch messages faster than we can
            // send, which is a condition for being able to multiplex packets from multiple
            // data streams.
            match Pin::new(&mut self.real_receiver).poll_recv(cx) {
                // in the case our real message channel stream was closed, we should also indicate we are closed
                // (and whoever is using the stream should panic)
                Poll::Ready(None) => Poll::Ready(None),

                Poll::Ready(Some((real_messages, conn_id))) => {
                    tracing::trace!("handling real_messages: size: {}", real_messages.len());

                    self.transmission_buffer.store(&conn_id, real_messages);
                    // SAFETY: we just stored the message
                    #[allow(clippy::expect_used)]
                    let real_next = self.pop_next_message().expect("Just stored one");

                    Poll::Ready(Some(StreamMessage::Real(Box::new(real_next))))
                }

                Poll::Pending => {
                    if let Some(real_next) = self.pop_next_message() {
                        Poll::Ready(Some(StreamMessage::Real(Box::new(real_next))))
                    } else {
                        // otherwise construct a dummy one
                        Poll::Ready(Some(StreamMessage::Cover))
                    }
                }
            }
        } else {
            // we never set an initial delay - let's do it now
            cx.waker().wake_by_ref();

            let sampled = sample_poisson_duration(
                &mut self.rng,
                self.config.traffic.message_sending_average_delay,
            );

            let next_delay = Box::pin(sleep(sampled));
            self.next_delay = Some(next_delay);

            Poll::Pending
        }
    }

    fn poll_immediate(&mut self, cx: &mut Context<'_>) -> Poll<Option<StreamMessage>> {
        // Start by checking if we have any incoming messages about closed connections
        if let Poll::Ready(Some(id)) = Pin::new(&mut self.client_connection_rx).poll_next(cx) {
            match id {
                ConnectionCommand::Close(id) => self.on_close_connection(id),
            }
        }

        match Pin::new(&mut self.real_receiver).poll_recv(cx) {
            // in the case our real message channel stream was closed, we should also indicate we are closed
            // (and whoever is using the stream should panic)
            Poll::Ready(None) => Poll::Ready(None),

            Poll::Ready(Some((real_messages, conn_id))) => {
                tracing::trace!("handling real_messages: size: {}", real_messages.len());

                // First store what we got for the given connection id
                self.transmission_buffer.store(&conn_id, real_messages);
                // SAFETY: we just stored the message
                #[allow(clippy::expect_used)]
                let real_next = self.pop_next_message().expect("we just added one");

                Poll::Ready(Some(StreamMessage::Real(Box::new(real_next))))
            }

            Poll::Pending => {
                if let Some(real_next) = self.pop_next_message() {
                    Poll::Ready(Some(StreamMessage::Real(Box::new(real_next))))
                } else {
                    Poll::Pending
                }
            }
        }
    }

    // r[impl NYM-REQ-00606]
    fn poll_next_message(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<StreamMessage>> {
        if self.config.traffic.disable_main_poisson_packet_distribution {
            self.poll_immediate(cx)
        } else {
            self.poll_poisson(cx)
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn log_status(&self) {
        let packets = self.transmission_buffer.total_size();
        let lanes = self.transmission_buffer.lanes();
        let mult = self.sending_delay_controller.current_multiplier();
        let delay = self.current_average_message_sending_delay().as_millis();

        let lane_status = lanes
            .iter()
            .map(|lane_name| {
                let lane_length = self.transmission_buffer.lane_length(lane_name).unwrap_or(0);
                format!("{lane_name:?}: {lane_length}")
            })
            .collect::<Vec<String>>()
            .join(", ");

        let status_str = if self.config.traffic.disable_main_poisson_packet_distribution {
            format!("Packet backlog: {lane_status}, no delay")
        } else {
            format!("Packet backlog: {lane_status}, avg delay: {delay}ms ({mult})")
        };

        if packets > 1000 {
            tracing::warn!("{status_str}");
        } else if packets > 0 {
            tracing::info!("{status_str}");
        } else {
            tracing::debug!("{status_str}");
        }

        // leave the code commented in case somebody wanted to restore this logic with a different channel
        // // Send status message to whoever is listening (possibly UI)
        // if mult == self.sending_delay_controller.max_multiplier() {
        //     shutdown.send_status_msg(Box::new(ClientCoreStatusMessage::GatewayIsVerySlow));
        // } else if mult > self.sending_delay_controller.min_multiplier() {
        //     shutdown.send_status_msg(Box::new(ClientCoreStatusMessage::GatewayIsSlow));
        // }
    }

    // r[impl NYM-REQ-00608]
    pub(crate) async fn run(&mut self) {
        debug!("Started OutQueueControl with graceful shutdown support");

        // avoid borrow on self
        let shutdown_token = self.shutdown_token.clone();
        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut status_timer = tokio::time::interval(Duration::from_secs(5));

            loop {
                tokio::select! {
                    biased;
                    _ = shutdown_token.cancelled() => {
                        tracing::trace!("OutQueueControl: Received shutdown");
                        break;
                    }
                    _ = status_timer.tick() => {
                        self.log_status();
                    }
                    next_message = self.next() => if let Some(next_message) = next_message {
                        self.on_message(next_message).await;
                    } else {
                        tracing::trace!("OutQueueControl: Stopping since channel closed");
                        break;
                    }
                }
            }
        }

        #[cfg(target_arch = "wasm32")]
        {
            loop {
                tokio::select! {
                    biased;
                    _ = shutdown_token.cancelled() => {
                        tracing::trace!("OutQueueControl: Received shutdown");
                        break;
                    }
                    next_message = self.next() => if let Some(next_message) = next_message {
                        self.on_message(next_message).await;
                    } else {
                        tracing::trace!("OutQueueControl: Stopping since channel closed");
                        break;
                    }
                }
            }
        }
        tracing::debug!("OutQueueControl: Exiting");
    }
}

impl<R> Stream for OutQueueControl<R>
where
    R: CryptoRng + Rng + Unpin,
{
    type Item = StreamMessage;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.poll_next_message(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::cover_traffic_stream::tests::TestNetwork;
    use crate::client::mix_traffic::BatchMixMessageReceiver;
    use futures::FutureExt;
    use nym_sphinx::addressing::nodes::DESTINATION_TO_DROP_PACKETS_BYTES;
    use rand::SeedableRng;
    use rand_chacha::ChaCha8Rng;
    use tokio::time::{Instant, sleep_until};

    struct TestQueue {
        control: OutQueueControl<ChaCha8Rng>,
        real_tx: BatchRealMessageSender,
        mix_rx: BatchMixMessageReceiver,
    }

    fn out_queue_control(
        network: &TestNetwork,
        topology_access: TopologyAccessor,
        shutdown_token: ShutdownToken,
    ) -> TestQueue {
        out_queue_control_with(
            network,
            topology_access,
            shutdown_token,
            config::Traffic::default(),
        )
    }

    fn out_queue_control_with(
        network: &TestNetwork,
        topology_access: TopologyAccessor,
        shutdown_token: ShutdownToken,
        traffic: config::Traffic,
    ) -> TestQueue {
        let (real_tx, real_rx) = tokio::sync::mpsc::channel(8);
        let (mix_tx, mix_rx) = tokio::sync::mpsc::channel(8);
        let (sent_tx, _) = futures::channel::mpsc::unbounded();
        let (_, connection_rx) = futures::channel::mpsc::unbounded();
        let control = OutQueueControl::new(
            Config::new(
                network.ack_key.clone(),
                network.address,
                Duration::ZERO,
                traffic,
                0.7,
            ),
            ChaCha8Rng::seed_from_u64(42),
            sent_tx,
            mix_tx,
            real_rx,
            topology_access,
            LaneQueueLengths::new(),
            connection_rx,
            ClientStatsSender::new(None, shutdown_token.clone()),
            shutdown_token,
        );
        TestQueue {
            control,
            real_tx,
            mix_rx,
        }
    }

    // a deadline in the past makes the next slots due at once, so the tests do not wait on the clock
    fn make_slots_due(control: &mut OutQueueControl<ChaCha8Rng>) {
        control.next_delay = Some(Box::pin(sleep_until(
            Instant::now() - Duration::from_secs(1),
        )));
    }

    // r[verify NYM-REQ-00602]
    #[tokio::test]
    async fn idle_slot_carries_a_cover_packet() {
        let network = TestNetwork::new();
        let mut queue =
            out_queue_control(&network, network.topology_accessor(), ShutdownToken::new());
        make_slots_due(&mut queue.control);

        assert!(matches!(
            queue.control.next().now_or_never(),
            Some(Some(StreamMessage::Cover))
        ));
    }

    // r[verify NYM-REQ-00602]
    #[tokio::test]
    async fn queued_real_message_takes_the_slot_instead_of_cover() {
        let network = TestNetwork::new();
        let mut queue =
            out_queue_control(&network, network.topology_accessor(), ShutdownToken::new());
        make_slots_due(&mut queue.control);
        let packet = network.loop_cover_packet();
        let packet_bytes = packet.packet().to_bytes().unwrap();
        queue
            .real_tx
            .try_send((
                vec![RealMessage::new(packet, None)],
                TransmissionLane::General,
            ))
            .unwrap();

        let Some(Some(StreamMessage::Real(real))) = queue.control.next().now_or_never() else {
            panic!("the slot did not carry the queued real message")
        };
        assert_eq!(real.mix_packet.packet().to_bytes().unwrap(), packet_bytes);
    }

    // r[verify NYM-REQ-00602]
    // r[verify NYM-REQ-00604]
    #[tokio::test]
    async fn cover_slot_sends_a_regular_packet_that_its_gateway_discards() {
        let network = TestNetwork::new();
        let mut queue =
            out_queue_control(&network, network.topology_accessor(), ShutdownToken::new());

        queue.control.on_message(StreamMessage::Cover).await;
        let packet = queue.mix_rx.try_recv().unwrap().pop().unwrap();
        assert_eq!(packet.packet().len(), PacketSize::RegularPacket.size());

        // the topology has one gateway, so the random choice of a gateway always gives that one
        let (destination, _) = network.unwrap_all_hops(packet.into_packet());
        assert_eq!(destination.as_bytes(), DESTINATION_TO_DROP_PACKETS_BYTES);
    }

    // r[verify NYM-REQ-00607]
    #[tokio::test]
    async fn invalid_topology_skips_cover_slots_but_not_real_messages() {
        let network = TestNetwork::new();
        let mut queue =
            out_queue_control(&network, TopologyAccessor::new(false), ShutdownToken::new());

        queue.control.on_message(StreamMessage::Cover).await;
        assert!(queue.mix_rx.try_recv().is_err());

        let real = RealMessage::new(network.loop_cover_packet(), None);
        queue
            .control
            .on_message(StreamMessage::Real(Box::new(real)))
            .await;
        assert!(queue.mix_rx.try_recv().is_ok());
    }

    // r[verify NYM-REQ-00607]
    #[tokio::test]
    async fn backpressure_multiplies_the_mean_interval_by_one_to_six() {
        let network = TestNetwork::new();
        let mut queue =
            out_queue_control(&network, network.topology_accessor(), ShutdownToken::new());
        let configured = config::Traffic::default().message_sending_average_delay;
        let controller = &mut queue.control.sending_delay_controller;

        for _ in 0..10 {
            controller.increase_delay_multiplier();
        }
        assert_eq!(
            queue.control.current_average_message_sending_delay(),
            configured * 6
        );

        let controller = &mut queue.control.sending_delay_controller;
        for _ in 0..10 {
            controller.decrease_delay_multiplier();
        }
        assert_eq!(
            queue.control.current_average_message_sending_delay(),
            configured
        );
    }

    // r[verify NYM-REQ-00607]
    #[tokio::test]
    async fn a_full_gateway_channel_raises_the_mean_interval() {
        let network = TestNetwork::new();
        let mut queue =
            out_queue_control(&network, network.topology_accessor(), ShutdownToken::new());
        let configured = config::Traffic::default().message_sending_average_delay;
        while queue.control.mix_tx.try_send(Vec::new()).is_ok() {}

        // the controller changes its multiplier at most once a second, on the real clock
        tokio::time::sleep(Duration::from_millis(1100)).await;
        queue.control.adjust_current_average_message_sending_delay();

        assert_eq!(
            queue.control.current_average_message_sending_delay(),
            configured * 2
        );
    }

    // r[verify NYM-REQ-00606]
    #[tokio::test]
    async fn with_no_poisson_distribution_real_messages_go_at_once_and_no_cover() {
        let network = TestNetwork::new();
        let traffic = config::Traffic {
            disable_main_poisson_packet_distribution: true,
            ..Default::default()
        };
        let mut queue = out_queue_control_with(
            &network,
            network.topology_accessor(),
            ShutdownToken::new(),
            traffic,
        );

        assert!(queue.control.next().now_or_never().is_none());

        let real = RealMessage::new(network.loop_cover_packet(), None);
        queue
            .real_tx
            .try_send((vec![real], TransmissionLane::General))
            .unwrap();
        assert!(matches!(
            queue.control.next().now_or_never(),
            Some(Some(StreamMessage::Real(_)))
        ));
        assert!(queue.control.next().now_or_never().is_none());
    }

    // r[verify NYM-REQ-00608]
    #[tokio::test]
    async fn main_stream_stops_when_the_shutdown_token_is_cancelled() {
        let network = TestNetwork::new();
        let shutdown_token = ShutdownToken::new();
        let mut queue = out_queue_control(
            &network,
            network.topology_accessor(),
            shutdown_token.clone(),
        );
        let run = queue.control.run();
        tokio::pin!(run);

        assert!(futures::poll!(&mut run).is_pending());
        shutdown_token.cancel();
        assert!(futures::poll!(&mut run).is_ready());
    }
}
