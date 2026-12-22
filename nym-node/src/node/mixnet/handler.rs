// Copyright 2024 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use crate::node::key_rotation::active_keys::SphinxKeyGuard;
use crate::node::mixnet::shared::SharedData;
use crate::node::mixnet::shared::final_hop::{FinalHopKind, FinalHopResult};
use futures::StreamExt;
use nym_mixnet_client::metrics::{MixnetMetric, PacketTrace, Traced};
use nym_noise::connection::Connection;
use nym_noise::upgrade_noise_responder;
use nym_sphinx_addressing::nodes::DESTINATION_TO_DROP_PACKETS_BYTES;
use nym_sphinx_forwarding::packet::MixPacket;
use nym_sphinx_framing::codec::NymCodec;
use nym_sphinx_framing::packet::FramedNymPacket;
use nym_sphinx_framing::processing::{
    MixProcessingResult, MixProcessingResultData, PacketProcessingError, PartiallyUnwrappedPacket,
    PartialyUnwrappedPacketWithKeyRotation, ProcessedFinalHop, process_framed_packet,
};
use nym_sphinx_params::SphinxKeyRotation;
use nym_sphinx_types::{Delay, DestinationAddressBytes, REPLAY_TAG_SIZE};
use std::collections::HashMap;
use std::mem;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::time::Instant;
use tokio_util::codec::Framed;
use tracing::{Span, debug, error, instrument, trace, warn};

/// How often (in packets) the stream-level span updates its packet count.
const SPAN_UPDATE_INTERVAL: u64 = 10_000;

/// Instant at which a connection idle since `last_activity` should be closed, or `None` if idle
/// reaping is disabled (`timeout` is zero).
fn idle_deadline(last_activity: Instant, timeout: Duration) -> Option<Instant> {
    (!timeout.is_zero()).then(|| last_activity + timeout)
}

struct PendingReplayCheckPackets {
    // map of rotation id used for packet creation to the packets (each carrying the latency
    // trace started at receive, so the deferral wait is attributed to the ReplayCheck stage)
    packets: HashMap<u32, Vec<Traced<PartiallyUnwrappedPacket>>>,
    last_acquired_mutex: Instant,
}

impl PendingReplayCheckPackets {
    fn new() -> PendingReplayCheckPackets {
        PendingReplayCheckPackets {
            packets: Default::default(),
            last_acquired_mutex: Instant::now(),
        }
    }

    fn reset(&mut self, now: Instant) -> HashMap<u32, Vec<Traced<PartiallyUnwrappedPacket>>> {
        self.last_acquired_mutex = now;
        mem::take(&mut self.packets)
    }

    fn push(
        &mut self,
        now: Instant,
        packet: PartialyUnwrappedPacketWithKeyRotation,
        trace: PacketTrace,
    ) {
        if self.packets.is_empty() {
            self.last_acquired_mutex = now;
        }
        self.packets
            .entry(packet.used_key_rotation)
            .or_default()
            .push(Traced::new(packet.packet, trace))
    }

    fn total_count(&self) -> usize {
        self.packets.values().map(|v| v.len()).sum()
    }

    /// Instant at which the currently-deferred batch must be flushed, or `None` if nothing is pending.
    fn flush_deadline(&self, deferral: Duration) -> Option<Instant> {
        (self.total_count() > 0).then(|| self.last_acquired_mutex + deferral)
    }

    fn replay_tags(&self) -> HashMap<u32, Vec<&[u8; REPLAY_TAG_SIZE]>> {
        let mut replay_tags = HashMap::with_capacity(self.packets.len());
        'outer: for (rotation_id, packets) in &self.packets {
            let mut rotation_replay_tags = Vec::with_capacity(packets.len());
            for packet in packets {
                let Some(replay_tag) = packet.inner.replay_tag() else {
                    error!(
                        "corrupted batch of {} packets - replay tag was missing",
                        self.packets.len()
                    );
                    replay_tags.insert(*rotation_id, Vec::new());
                    continue 'outer;
                };
                rotation_replay_tags.push(replay_tag);
            }
            replay_tags.insert(*rotation_id, rotation_replay_tags);
        }
        replay_tags
    }
}

pub(crate) struct ConnectionHandler {
    shared: SharedData,
    remote_address: SocketAddr,

    // packets pending for replay detection
    pending_packets: PendingReplayCheckPackets,

    // per-connection monotonic counter driving 1-in-N latency-trace sampling
    trace_sampler: u64,
}

impl Drop for ConnectionHandler {
    fn drop(&mut self) {
        self.shared
            .metrics
            .network
            .disconnected_ingress_mixnet_client()
    }
}

impl ConnectionHandler {
    pub(crate) fn new(shared: &SharedData, remote_address: SocketAddr) -> Self {
        shared.metrics.network.new_active_ingress_mixnet_client();

        ConnectionHandler {
            shared: SharedData {
                processing_config: shared.processing_config,
                sphinx_keys: shared.sphinx_keys.clone(),
                replay_protection_filter: shared.replay_protection_filter.clone(),
                mixnet_forwarder: shared.mixnet_forwarder.clone(),
                final_hop: shared.final_hop.clone(),
                noise_config: shared.noise_config.clone(),
                metrics: shared.metrics.clone(),
                authorised_network_monitor_agents: shared.authorised_network_monitor_agents.clone(),
                shutdown_token: shared.shutdown_token.child_token(),
            },
            remote_address,
            pending_packets: PendingReplayCheckPackets::new(),
            trace_sampler: 0,
        }
    }

    /// Start a latency trace for a freshly received packet, sampling 1-in-N (rate from config,
    /// 0 disables). Sampling is per-connection, which still yields ~1/N of total traffic.
    fn start_trace(&mut self, packet: FramedNymPacket) -> Traced<FramedNymPacket> {
        let rate = self.shared.processing_config.egress_trace_sample_rate;
        let sampled = rate != 0 && {
            let n = self.trace_sampler;
            self.trace_sampler = n.wrapping_add(1);
            n.is_multiple_of(rate)
        };
        Traced::new(packet, PacketTrace::start(sampled))
    }

    /// Check if the current connection is from an authorised Network Monitor agent.
    ///
    /// # Replay Protection Bypass
    ///
    /// Network Monitor agents are granted special privileges to bypass replay protection.
    /// This allows them to intentionally send replayed packets for testing purposes to reduce
    /// the processing required to generate enough packets required for stress testing.
    ///
    /// # Security
    ///
    /// - Authorisation is controlled on-chain via the Network Monitors smart contract
    /// - Only specific IP addresses can bypass replay protection (not public keys or other identifiers)
    /// - All bypass events are logged and tracked via Prometheus metrics
    /// - Regular nodes cannot bypass replay protection under any circumstances
    ///
    /// # Authorisation Source
    ///
    /// The list of authorised IPs is:
    /// 1. Initially loaded from the contract at node startup
    /// 2. Updated in real-time via blockchain subscription (see `NetworkMonitorAgentsModule`)
    /// 3. Shared across all connection handlers via lock-free `ArcSwap`
    fn is_from_authorised_network_monitor_agent(&self) -> bool {
        self.shared
            .authorised_network_monitor_agents
            .is_known(&self.remote_address.ip())
    }

    // r[impl NYM-REQ-00612]
    /// Determine instant at which packet should get forwarded to the next hop.
    /// By using [`Instant`] rather than explicit [`Duration`], we minimise the effects of
    /// the skew caused by being stuck in the channel queue.
    /// This method also clamps the maximum allowed delay so that nobody could send a bunch of packets
    /// with, for example, delays of 1 year thus causing denial of service
    fn create_delay_target(&self, now: Instant, delay: Option<Delay>) -> Option<Instant> {
        let delay = delay?.to_duration();

        let delay = if delay > self.shared.processing_config.maximum_packet_delay {
            self.shared.processing_config.maximum_packet_delay
        } else {
            delay
        };
        trace!(
            "received packet will be delayed for {}ms",
            delay.as_millis()
        );

        Some(now + delay)
    }

    // r[impl NYM-REQ-00612]
    #[instrument(
        name = "mixnode.forward_packet",
        skip(self, mix_packet, delay, trace),
        level = "debug",
        fields(
            remote_addr = %self.remote_address,
            delay_ms = tracing::field::Empty,
        )
    )]
    fn handle_forward_packet(
        &self,
        now: Instant,
        mix_packet: MixPacket,
        delay: Option<Delay>,
        network_monitor_packet: bool,
        trace: PacketTrace,
    ) {
        if !self.shared.processing_config.forward_hop_processing_enabled {
            warn!(
                event = "packet.dropped.forward_disabled",
                remote_addr = %self.remote_address,
                "dropping packet: forward hop processing disabled"
            );
            self.shared.dropped_forward_packet(self.remote_address.ip());
            return;
        }

        let forward_instant = self.create_delay_target(now, delay);
        if let Some(target) = forward_instant {
            Span::current().record(
                "delay_ms",
                target.saturating_duration_since(now).as_millis() as u64,
            );
        }
        self.shared
            .forward_mix_packet(mix_packet, forward_instant, network_monitor_packet, trace);
    }

    #[instrument(
        name = "mixnode.final_hop",
        skip(self, final_hop_data, trace),
        level = "debug",
        fields(
            remote_addr = %self.remote_address,
            client_online,
            disk_fallback = false,
            ack_forwarded = false,
        )
    )]
    async fn handle_final_hop(
        &self,
        final_hop_data: ProcessedFinalHop,
        network_monitor_packet: bool,
        trace: PacketTrace,
    ) {
        if !self.shared.processing_config.final_hop_processing_enabled {
            warn!(
                event = "packet.dropped.final_hop_disabled",
                remote_addr = %self.remote_address,
                "dropping packet: final hop processing disabled"
            );
            self.shared
                .dropped_final_hop_packet(self.remote_address.ip());
            return;
        }

        let client = final_hop_data.destination;
        let message = final_hop_data.message;
        let has_ack = final_hop_data.forward_ack.is_some();

        // r[impl NYM-REQ-00603]
        let packet_type = if network_monitor_packet {
            FinalHopKind::NetworkMonitor
        } else if client == DestinationAddressBytes::from_bytes(DESTINATION_TO_DROP_PACKETS_BYTES) {
            FinalHopKind::CoverDrop
        } else {
            FinalHopKind::Client
        };

        // if possible push the message directly to the client, otherwise fall back to disk -
        // unless it's a drop cover packet or it came from a monitor, whose packets are never persisted
        match self
            .shared
            .deliver_final_hop(client, message, packet_type)
            .await
        {
            FinalHopResult::Delivered => {
                Span::current().record("client_online", true);
                if network_monitor_packet {
                    self.shared
                        .metrics
                        .mixnet
                        .egress
                        .add_monitor_final_hop_packet_delivered();
                }
                trace!("Pushed received packet to {client}");
            }
            FinalHopResult::Stored => {
                Span::current().record("client_online", false);
                Span::current().record("disk_fallback", true);
                self.shared
                    .metrics
                    .mixnet
                    .egress
                    .add_disk_persisted_packet();
                trace!("Stored packet for {client}")
            }
            FinalHopResult::StoreFailed(err) => {
                Span::current().record("client_online", false);
                error!("Failed to store client data - {err}");
            }
            FinalHopResult::DroppedNoSession => {
                // The packet is meant to be dropped, so no reason to mark the client
                // status or alter the existing metrics which don't take this into account
                // If later these drops need to be counted, a specific metric should be added
                if !matches!(packet_type, FinalHopKind::CoverDrop) {
                    Span::current().record("client_online", false);
                    debug!(
                        event = "packet.dropped.unknown_recipient",
                        remote_addr = %self.remote_address,
                        "dropping packet: no live session for {client}"
                    );
                }
                match packet_type {
                    FinalHopKind::NetworkMonitor => self
                        .shared
                        .metrics
                        .mixnet
                        .egress
                        .add_monitor_final_hop_packet_dropped(),
                    FinalHopKind::Client => self
                        .shared
                        .metrics
                        .mixnet
                        .egress
                        .add_unknown_recipient_dropped_packet(),
                    _ => {}
                }
                self.shared
                    .dropped_final_hop_packet(self.remote_address.ip());
            }
        }

        // forward the ack regardless of what happened to the payload (pushed, stored, or dropped);
        // making it conditional would leak the recipient's state to the sender
        self.shared
            .forward_ack_packet(final_hop_data.forward_ack, trace);
        if has_ack {
            Span::current().record("ack_forwarded", true);
        }
    }

    fn within_deferral_threshold(&self, now: Instant) -> bool {
        let time_threshold = now
            .saturating_duration_since(self.pending_packets.last_acquired_mutex)
            <= self
                .shared
                .processing_config
                .maximum_replay_detection_deferral;

        let count_threshold = self.pending_packets.total_count()
            < self
                .shared
                .processing_config
                .maximum_replay_detection_pending_packets;

        // time threshold is ignored if we currently have 0 packets queued up
        if self.pending_packets.packets.is_empty() {
            return true;
        }

        trace!(
            "within deferral time threshold: {time_threshold}, count threshold: {count_threshold}"
        );

        if !time_threshold {
            warn!(
                event = "replay_detection.deferral_exceeded",
                threshold_type = "time",
                deferred_count = self.pending_packets.total_count(),
                deferral_ms = now.saturating_duration_since(self.pending_packets.last_acquired_mutex).as_millis() as u64,
                remote_addr = %self.remote_address,
                "{}: time deferral threshold exceeded with {} pending packets",
                self.remote_address,
                self.pending_packets.total_count()
            )
        }

        if !count_threshold {
            warn!(
                event = "replay_detection.deferral_exceeded",
                threshold_type = "count",
                deferred_count = self.pending_packets.total_count(),
                remote_addr = %self.remote_address,
                "{}: count deferral threshold exceeded",
                self.remote_address
            )
        }

        time_threshold && count_threshold
    }

    /// Resolve the sphinx key for the given rotation, recording the rotation
    /// label on the current tracing span.  Returns `ExpiredKey` if the requested
    /// odd/even key has already been rotated out.
    fn resolve_rotation_key(
        &self,
        rotation: SphinxKeyRotation,
    ) -> Result<SphinxKeyGuard, PacketProcessingError> {
        let rotation_label = match rotation {
            SphinxKeyRotation::Unknown => "unknown",
            SphinxKeyRotation::OddRotation => "odd",
            SphinxKeyRotation::EvenRotation => "even",
        };
        Span::current().record("key_rotation", rotation_label);

        match rotation {
            SphinxKeyRotation::Unknown => Ok(self.shared.sphinx_keys.primary()),
            SphinxKeyRotation::OddRotation => self.shared.sphinx_keys.odd().ok_or_else(|| {
                warn!(
                    event = "packet.dropped.expired_key",
                    key_rotation = "odd",
                    remote_addr = %self.remote_address,
                    "dropping packet: odd key rotation expired"
                );
                PacketProcessingError::ExpiredKey
            }),
            SphinxKeyRotation::EvenRotation => self.shared.sphinx_keys.even().ok_or_else(|| {
                warn!(
                    event = "packet.dropped.expired_key",
                    key_rotation = "even",
                    remote_addr = %self.remote_address,
                    "dropping packet: even key rotation expired"
                );
                PacketProcessingError::ExpiredKey
            }),
        }
    }

    #[instrument(
        name = "mixnode.sphinx_partial_unwrap",
        skip(self, packet),
        level = "debug",
        fields(key_rotation, unwrap_result,)
    )]
    fn try_partially_unwrap_packet(
        &self,
        packet: FramedNymPacket,
    ) -> Result<PartialyUnwrappedPacketWithKeyRotation, PacketProcessingError> {
        let rotation = packet.header().key_rotation;

        let result = match rotation {
            SphinxKeyRotation::Unknown => {
                // Unknown rotation: try primary, fallback to secondary
                let primary = self.resolve_rotation_key(rotation)?;
                let primary_rotation = primary.rotation_id();

                match PartiallyUnwrappedPacket::new(packet, primary.inner().as_ref()) {
                    Ok(unwrapped_packet) => {
                        Ok(unwrapped_packet.with_key_rotation(primary_rotation))
                    }
                    Err((packet, err)) => {
                        if let Some(secondary) = self.shared.sphinx_keys.secondary() {
                            let secondary_rotation = secondary.rotation_id();
                            PartiallyUnwrappedPacket::new(packet, secondary.inner().as_ref())
                                .map_err(|(_, err)| err)
                                .map(|p| p.with_key_rotation(secondary_rotation))
                        } else {
                            Err(err)
                        }
                    }
                }
            }
            _ => {
                let key = self.resolve_rotation_key(rotation)?;
                let rotation_id = key.rotation_id();
                PartiallyUnwrappedPacket::new(packet, key.inner().as_ref())
                    .map_err(|(_, err)| err)
                    .map(|p| p.with_key_rotation(rotation_id))
            }
        };

        Span::current().record("unwrap_result", if result.is_ok() { "ok" } else { "err" });
        result
    }

    async fn handle_received_packet_with_replay_detection(
        &mut self,
        now: Instant,
        packet: Traced<FramedNymPacket>,
    ) {
        let mut trace = packet.trace;
        let packet = packet.inner;

        // 1. derive and expand shared secret
        // also check the header integrity
        let partially_unwrapped = match self.try_partially_unwrap_packet(packet) {
            Ok(unwrapped) => unwrapped,
            Err(err) => {
                trace!("failed to process received mix packet: {err}");
                warn!(
                    event = "packet.dropped.malformed",
                    error = %err,
                    remote_addr = %self.remote_address,
                    "dropping malformed packet"
                );
                self.shared
                    .metrics
                    .mixnet
                    .ingress_malformed_packet(self.remote_address.ip());
                return;
            }
        };

        // close out the Unwrap stage (partial unwrap: shared secret + header MAC)
        trace.record(MixnetMetric::Unwrap);
        self.pending_packets.push(now, partially_unwrapped, trace);

        // 2. check for packet replay
        // 2.1 first try it without locking
        if self.handle_pending_packets_batch_no_locking(now).await {
            return;
        }

        // 2.2 if we're within deferral threshold, just leave it queued up for another call
        if self.within_deferral_threshold(now) {
            return;
        }

        // 2.3. otherwise block until we obtain the lock and clear the whole batch
        self.handle_pending_packets_batch(now).await;
    }

    async fn handle_unwrapped_packet(
        &self,
        now: Instant,
        unwrapped_packet: Result<MixProcessingResult, PacketProcessingError>,
        network_monitor_packet: bool,
        trace: PacketTrace,
    ) {
        // 2. increment our favourite metrics stats
        self.shared
            .update_metrics(&unwrapped_packet, self.remote_address.ip());

        // 3. forward the packet to the relevant sink (if enabled)
        match unwrapped_packet {
            Err(err) => {
                trace!("failed to process received mix packet: {err}");
            }
            Ok(processed_packet) => match processed_packet.processing_data {
                MixProcessingResultData::ForwardHop { packet, delay } => {
                    self.handle_forward_packet(now, packet, delay, network_monitor_packet, trace);
                }
                MixProcessingResultData::FinalHop { final_hop_data } => {
                    self.handle_final_hop(final_hop_data, network_monitor_packet, trace)
                        .await;
                }
            },
        }
    }

    // r[impl NYM-REQ-00620]
    async fn handle_post_replay_detection_packets(
        &self,
        now: Instant,
        packets: HashMap<u32, Vec<Traced<PartiallyUnwrappedPacket>>>,
        replay_check_results: HashMap<u32, Vec<bool>>,
    ) {
        let mut replays_detected: u64 = 0;
        for (rotation_id, packets) in packets {
            let Some(replay_checks) = replay_check_results.get(&rotation_id) else {
                // this should never happen, but if we messed up, and it does, don't panic, just drop the packets
                error!("inconsistent replay check result - no values for rotation {rotation_id}");
                continue;
            };
            for (traced, &replayed) in packets.into_iter().zip(replay_checks) {
                let Traced {
                    inner: packet,
                    mut trace,
                } = traced;
                // CRITICAL SECURITY DECISION POINT: Replay Protection Bypass for Network Monitors
                //
                // This is where we decide whether to enforce replay protection for this packet.
                // The decision tree is:
                //
                // 1. Is packet replayed? (bloomfilter check already completed)
                //    NO  → Process normally (finalise_unwrapping)
                //    YES → Go to step 2
                //
                // 2. Is source IP an authorised network monitor?
                //    YES → BYPASS replay protection, process packet normally
                //    NO  → DROP packet, increment metrics, log warning
                //
                // Why we allow network monitors to replay:
                // - They need to be able to generate high volumes of packets in short bursts
                // - Authorisation is on-chain and strictly controlled
                //
                // All bypass activity is tracked via `ingress_network_monitor_packet` metric.
                let network_monitor_packet = self.is_from_authorised_network_monitor_agent();
                if replayed && !network_monitor_packet {
                    replays_detected += 1;
                    warn!(
                        event = "packet.dropped.replay",
                        remote_addr = %self.remote_address,
                        rotation_id,
                        "dropping replayed packet"
                    );
                    trace.record(MixnetMetric::ReplayCheck);
                    self.handle_unwrapped_packet(
                        now,
                        Err(PacketProcessingError::PacketReplay),
                        network_monitor_packet,
                        trace,
                    )
                    .await;
                    continue;
                }

                // finalise the (expensive) full unwrapping, then close out the ReplayCheck stage:
                // it spans partial-unwrap -> deferral -> replay check -> finalise
                let unwrapped_packet = packet.finalise_unwrapping();
                trace.record(MixnetMetric::ReplayCheck);
                self.handle_unwrapped_packet(now, unwrapped_packet, network_monitor_packet, trace)
                    .await;
            }
        }
        if replays_detected > 0 {
            debug!(
                replays_detected,
                remote_addr = %self.remote_address,
                "replay detection batch completed with replays"
            );
        }
    }

    async fn handle_pending_packets_batch_no_locking(&mut self, now: Instant) -> bool {
        let replay_tags = self.pending_packets.replay_tags();
        if replay_tags.is_empty() {
            return false;
        }

        let replay_check_results = match self
            .shared
            .replay_protection_filter
            .batch_try_check_and_set(&replay_tags)
        {
            None => return false,
            Some(Ok(replay_check_results)) => replay_check_results,
            Some(Err(_)) => {
                // our mutex got poisoned - we have to shut down
                error!("CRITICAL FAILURE: replay bloomfilter mutex poisoning!");
                self.shared.shutdown_token.cancel();
                return false;
            }
        };

        let batch = self.pending_packets.reset(now);
        self.handle_post_replay_detection_packets(now, batch, replay_check_results)
            .await;
        true
    }

    #[instrument(
        name = "mixnode.replay_check_batch",
        skip(self),
        level = "debug",
        fields(batch_size, mutex_wait_ms,)
    )]
    async fn handle_pending_packets_batch(&mut self, now: Instant) {
        let replay_tags = self.pending_packets.replay_tags();
        if replay_tags.is_empty() {
            return;
        }

        let batch_size = self.pending_packets.total_count();
        Span::current().record("batch_size", batch_size as u64);

        let mutex_start = Instant::now();
        let Ok(replay_check_results) = self
            .shared
            .replay_protection_filter
            .batch_check_and_set(&replay_tags)
        else {
            // our mutex got poisoned - we have to shut down
            error!("CRITICAL FAILURE: replay bloomfilter mutex poisoning!");
            self.shared.shutdown_token.cancel();
            return;
        };
        Span::current().record("mutex_wait_ms", mutex_start.elapsed().as_millis() as u64);

        let batch = self.pending_packets.reset(now);
        self.handle_post_replay_detection_packets(now, batch, replay_check_results)
            .await;
    }

    #[instrument(
        name = "mixnode.sphinx_full_unwrap",
        skip(self, packet),
        level = "debug",
        fields(key_rotation)
    )]
    fn try_full_unwrap_packet(
        &self,
        packet: FramedNymPacket,
    ) -> Result<MixProcessingResult, PacketProcessingError> {
        let key = self.resolve_rotation_key(packet.header().key_rotation)?;
        process_framed_packet(packet, key.inner().as_ref())
    }

    async fn handle_received_packet_with_no_replay_detection(
        &mut self,
        now: Instant,
        packet: Traced<FramedNymPacket>,
    ) {
        let mut trace = packet.trace;
        let packet = packet.inner;
        let unwrapped_packet = self.try_full_unwrap_packet(packet);
        // no replay batching on this path: the Unwrap stage covers the full unwrapping
        trace.record(MixnetMetric::Unwrap);

        let is_network_monitor_packet = self.is_from_authorised_network_monitor_agent();
        self.handle_unwrapped_packet(now, unwrapped_packet, is_network_monitor_packet, trace)
            .await;
    }

    // r[impl NYM-REQ-00620]
    #[instrument(skip(self, packet), level = "debug")]
    async fn handle_received_nym_packet(&mut self, packet: FramedNymPacket) {
        let now = Instant::now();
        let traced = self.start_trace(packet);

        // 1. attempt to unwrap the packet
        // if it's a sphinx packet attempt to do pre-processing and replay detection
        if traced.inner.is_sphinx() && !self.shared.replay_protection_filter.disabled() {
            self.handle_received_packet_with_replay_detection(now, traced)
                .await;
        } else {
            // otherwise just skip that whole procedure and go straight to payload unwrapping
            // (assuming the basic framing is valid)
            self.handle_received_packet_with_no_replay_detection(now, traced)
                .await;
        };
    }

    #[instrument(
        name = "mixnode.connection",
        skip(self, socket),
        level = "debug",
        fields(
            remote = %self.remote_address,
            noise_handshake_ms = tracing::field::Empty,
        )
    )]
    pub(crate) async fn handle_connection(&mut self, socket: TcpStream) {
        let handshake_start = Instant::now();
        let noise_stream = match upgrade_noise_responder(socket, &self.shared.noise_config).await {
            Ok(noise_stream) => noise_stream,
            Err(err) => {
                Span::current().record(
                    "noise_handshake_ms",
                    handshake_start.elapsed().as_millis() as u64,
                );
                warn!(
                    event = "connection.failed.noise",
                    remote_addr = %self.remote_address,
                    error = %err,
                    "Noise responder handshake failed"
                );
                return;
            }
        };
        Span::current().record(
            "noise_handshake_ms",
            handshake_start.elapsed().as_millis() as u64,
        );
        debug!(
            "Noise responder handshake completed for {:?}",
            self.remote_address
        );
        self.handle_stream(Framed::new(noise_stream, NymCodec))
            .await
    }

    #[instrument(
        name = "mixnode.stream",
        skip(self, mixnet_connection),
        level = "debug",
        fields(
            remote = %self.remote_address,
            packets_processed = 0u64,
            exit_reason,
        )
    )]
    pub(crate) async fn handle_stream(
        &mut self,
        mut mixnet_connection: Framed<Connection<TcpStream>, NymCodec>,
    ) {
        let mut packets_processed: u64 = 0;
        // reset by every received packet; drives the idle-connection reaping below
        let mut last_activity = Instant::now();
        loop {
            // make sure pending packets are not stuck in the queue if we don't get any more packets
            // from this sender
            let flush_deadline = self.pending_packets.flush_deadline(
                self.shared
                    .processing_config
                    .maximum_replay_detection_deferral,
            );
            // close the connection (freeing the task/socket) if no packets arrive for too long;
            // ingress is read-only, so without this a silently-gone peer would linger forever
            let idle_deadline = idle_deadline(
                last_activity,
                self.shared.processing_config.connection_idle_timeout,
            );

            tokio::select! {
                biased;
                // 1. check for cancellation
                _ = self.shared.shutdown_token.cancelled() => {
                    trace!("connection handler: received shutdown");
                    Span::current().record("exit_reason", "shutdown");
                    break
                }
                // 2. handle any incoming packet
                maybe_framed_nym_packet = mixnet_connection.next() => {
                    match maybe_framed_nym_packet {
                        Some(Ok(packet)) => {
                            last_activity = Instant::now();
                            self.handle_received_nym_packet(packet).await;
                            packets_processed += 1;
                            if packets_processed.is_multiple_of(SPAN_UPDATE_INTERVAL) {
                                Span::current().record("packets_processed", packets_processed);
                            }
                        }
                        Some(Err(err)) => {
                            warn!(
                                event = "connection.corrupted",
                                remote_addr = %self.remote_address,
                                error = %err,
                                packets_processed,
                                "connection stream corrupted"
                            );
                            Span::current().record("exit_reason", "corrupted");
                            Span::current().record("packets_processed", packets_processed);
                            break
                        }
                        None => {
                            debug!(
                                remote_addr = %self.remote_address,
                                packets_processed,
                                "connection closed by remote"
                            );
                            Span::current().record("exit_reason", "closed_by_remote");
                            Span::current().record("packets_processed", packets_processed);
                            break
                        }
                    }
                }
                // 3. check for the deferred pending packets
                _ = async move {
                    match flush_deadline {
                        Some(d) => tokio::time::sleep_until(d).await,
                        None => std::future::pending::<()>().await,
                    }
                } => {
                    self.handle_pending_packets_batch(Instant::now()).await;
                }
                // 4. reap the connection if it has been idle for too long
                _ = async move {
                    match idle_deadline {
                        Some(d) => tokio::time::sleep_until(d).await,
                        None => std::future::pending::<()>().await,
                    }
                } => {
                    debug!(
                        event = "connection.idle_timeout",
                        remote_addr = %self.remote_address,
                        packets_processed,
                        idle_secs = self.shared.processing_config.connection_idle_timeout.as_secs(),
                        "closing idle ingress mixnet connection"
                    );
                    Span::current().record("exit_reason", "idle_timeout");
                    Span::current().record("packets_processed", packets_processed);
                    self.shared.metrics.network.ingress_mixnet_idle_closed();
                    break
                }
            }
        }

        // drain any packets still deferred for replay-checking so they are forwarded
        // rather than silently dropped when the connection closes, errors, or shuts down
        self.handle_pending_packets_batch(Instant::now()).await;

        Span::current().record("packets_processed", packets_processed);
        debug!("exiting and closing connection");
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
pub(crate) mod tests {
    use super::*;
    use crate::config::MixnetDebug;
    use crate::node::key_rotation::active_keys::ActiveSphinxKeys;
    use crate::node::key_rotation::key::SphinxPrivateKey;
    use crate::node::mixnet::shared::ProcessingConfig;
    use crate::node::mixnet::shared::final_hop::tests::no_live_sessions;
    use crate::node::replay_protection::bloomfilter::{
        ReplayProtectionBloomfilters, RotationFilter,
    };
    use crate::node::routing_filter::network_filter::RoutableNetworkMonitors;
    use nym_crypto::asymmetric::x25519;
    use nym_mixnet_client::forwarder::{MixForwardingReceiver, mix_forwarding_channels};
    use nym_node_metrics::NymNodeMetrics;
    use nym_noise::config::{NoiseConfig, NoiseNetworkView};
    use nym_sphinx_addressing::nodes::NymNodeRoutingAddress;
    use nym_sphinx_params::{PacketSize, PacketType};
    use nym_sphinx_types::{
        DESTINATION_ADDRESS_LENGTH, Destination, DestinationAddressBytes, IDENTIFIER_LENGTH,
        NODE_ADDRESS_LENGTH, Node, NodeAddressBytes, NymPacket, PrivateKey, PublicKey,
    };
    use nym_task::ShutdownToken;
    use std::net::SocketAddr;
    use std::sync::Arc;

    fn random_pubkey() -> PublicKey {
        (&PrivateKey::random()).into()
    }

    // Build a real sphinx packet whose first hop validates against `key`, then partially
    // unwrap it - enough to land one entry in the pending replay-check batch.
    fn pending_packet(key: &PrivateKey) -> PartialyUnwrappedPacketWithKeyRotation {
        let route = [
            Node::new(
                NodeAddressBytes::from_bytes([1u8; NODE_ADDRESS_LENGTH]),
                key.into(),
            ),
            Node::new(
                NodeAddressBytes::from_bytes([2u8; NODE_ADDRESS_LENGTH]),
                random_pubkey(),
            ),
        ];
        let destination = Destination::new(
            DestinationAddressBytes::from_bytes([3u8; DESTINATION_ADDRESS_LENGTH]),
            [4u8; IDENTIFIER_LENGTH],
        );
        let delays: Vec<Delay> = std::iter::repeat_with(|| Delay::new_from_nanos(0))
            .take(route.len())
            .collect();
        let packet = NymPacket::sphinx_build_legacy(
            PacketSize::RegularPacket.payload_size(),
            b"x",
            &route,
            &destination,
            &delays,
        )
        .expect("failed to build test sphinx packet");
        let framed =
            FramedNymPacket::new(packet, PacketType::Mix, SphinxKeyRotation::Unknown, true);

        PartiallyUnwrappedPacket::new(framed, key)
            .map_err(|(_, err)| err)
            .expect("failed to partially unwrap test packet")
            .with_key_rotation(0)
    }

    pub(crate) fn mix_packet() -> MixPacket {
        let route = [Node::new(
            NodeAddressBytes::from_bytes([1u8; NODE_ADDRESS_LENGTH]),
            random_pubkey(),
        )];
        let destination = Destination::new(
            DestinationAddressBytes::from_bytes([3u8; DESTINATION_ADDRESS_LENGTH]),
            [4u8; IDENTIFIER_LENGTH],
        );
        let packet = NymPacket::sphinx_build_legacy(
            PacketSize::RegularPacket.payload_size(),
            b"x",
            &route,
            &destination,
            &[Delay::new_from_nanos(0)],
        )
        .expect("failed to build test sphinx packet");

        MixPacket::new(
            NymNodeRoutingAddress::Node("127.0.0.1:1789".parse().unwrap()),
            packet,
            PacketType::Mix,
            SphinxKeyRotation::Unknown,
        )
    }

    // A sphinx packet for the node with `first_hop`, with the same delay at each hop. Its second
    // hop is a socket address, so the node can forward the packet after it unwraps it.
    fn packet_for(first_hop: PublicKey, delay: Duration) -> FramedNymPacket {
        let next_hop: NodeAddressBytes =
            NymNodeRoutingAddress::from("127.0.0.1:1789".parse::<SocketAddr>().unwrap())
                .try_into()
                .expect("a socket address is a valid node address");
        let route = [
            Node::new(
                NodeAddressBytes::from_bytes([1u8; NODE_ADDRESS_LENGTH]),
                first_hop,
            ),
            Node::new(next_hop, random_pubkey()),
        ];
        let destination = Destination::new(
            DestinationAddressBytes::from_bytes([3u8; DESTINATION_ADDRESS_LENGTH]),
            [4u8; IDENTIFIER_LENGTH],
        );
        let delays: Vec<Delay> =
            std::iter::repeat_with(|| Delay::new_from_nanos(delay.as_nanos() as u64))
                .take(route.len())
                .collect();
        let packet = NymPacket::sphinx_build_legacy(
            PacketSize::RegularPacket.payload_size(),
            b"x",
            &route,
            &destination,
            &delays,
        )
        .expect("failed to build test sphinx packet");
        FramedNymPacket::new(packet, PacketType::Mix, SphinxKeyRotation::Unknown, true)
    }

    // Sends two copies of one packet to the handler, as a peer that replays a packet does.
    async fn send_twice(handler: &mut ConnectionHandler, first_hop: PublicKey) {
        let packet = packet_for(first_hop, Duration::ZERO).into_inner();
        let bytes = packet.to_bytes().unwrap();
        for _ in 0..2 {
            let copy = NymPacket::sphinx_from_bytes(&bytes).unwrap();
            handler
                .handle_received_nym_packet(FramedNymPacket::new(
                    copy,
                    PacketType::Mix,
                    SphinxKeyRotation::Unknown,
                    true,
                ))
                .await;
        }
    }

    async fn mixnode_handler() -> (ConnectionHandler, MixForwardingReceiver) {
        let (handler, receiver, _) =
            mixnode_handler_with(ReplayProtectionBloomfilters::new_disabled()).await;
        (handler, receiver)
    }

    // A handler with the default delay cap and no socket. The receiver gets what the handler
    // passes to the packet forwarder. The public key is the handler's sphinx key, rotation 0.
    async fn mixnode_handler_with(
        replay_filter: ReplayProtectionBloomfilters,
    ) -> (ConnectionHandler, MixForwardingReceiver, PublicKey) {
        let mut rng = rand::rng();
        let sphinx_key = SphinxPrivateKey::new(&mut rng, 0);
        let sphinx_private: &PrivateKey = sphinx_key.inner().as_ref();
        let sphinx_public = PublicKey::from(sphinx_private);
        let (forwarder, receiver) = mix_forwarding_channels();
        let processing_config = ProcessingConfig {
            maximum_packet_delay: MixnetDebug::default().maximum_forward_packet_delay,
            maximum_replay_detection_deferral: Duration::from_millis(50),
            maximum_replay_detection_pending_packets: 100,
            forward_hop_processing_enabled: true,
            final_hop_processing_enabled: false,
            egress_trace_sample_rate: 0,
            connection_idle_timeout: Duration::ZERO,
        };
        let shared = SharedData::new(
            processing_config,
            ActiveSphinxKeys::new_fresh(sphinx_key),
            replay_filter,
            forwarder,
            no_live_sessions().await,
            NoiseConfig::new(
                Arc::new(x25519::KeyPair::new(&mut rng)),
                NoiseNetworkView::new_empty(),
                Duration::from_secs(1),
            ),
            NymNodeMetrics::default(),
            RoutableNetworkMonitors::default(),
            ShutdownToken::new(),
        );
        let handler = ConnectionHandler::new(&shared, "127.0.0.1:1790".parse().unwrap());
        (handler, receiver, sphinx_public)
    }

    async fn replay_checking_handler() -> (ConnectionHandler, MixForwardingReceiver, PublicKey) {
        let primary = RotationFilter::new(1_000, 1e-5, 0, 0).unwrap();
        mixnode_handler_with(ReplayProtectionBloomfilters::new(primary, None)).await
    }

    // r[verify NYM-REQ-00620]
    #[tokio::test]
    async fn a_node_drops_and_counts_a_replayed_packet() {
        let (mut handler, mut receiver, key) = replay_checking_handler().await;

        send_twice(&mut handler, key).await;

        assert!(
            receiver.try_recv().is_ok(),
            "the node must forward the first copy"
        );
        assert!(
            receiver.try_recv().is_err(),
            "the node must drop the replayed copy"
        );
        let ingress = &handler.shared.metrics.mixnet.ingress;
        assert_eq!(ingress.replayed_packets_received(), 1);
    }

    // r[verify NYM-REQ-00400]
    // r[verify NYM-REQ-00620]
    #[tokio::test]
    async fn a_node_forwards_a_replayed_packet_from_an_authorised_network_monitor() {
        let (mut handler, mut receiver, key) = replay_checking_handler().await;
        handler
            .shared
            .authorised_network_monitor_agents
            .add_known(handler.remote_address.ip());

        send_twice(&mut handler, key).await;

        assert!(receiver.try_recv().is_ok());
        assert!(
            receiver.try_recv().is_ok(),
            "the node must forward the replayed copy"
        );
        let ingress = &handler.shared.metrics.mixnet.ingress;
        assert_eq!(ingress.replayed_packets_received(), 0);
    }

    // r[verify NYM-REQ-00620]
    #[tokio::test]
    async fn a_node_with_replay_protection_disabled_forwards_a_replayed_packet() {
        let (mut handler, mut receiver, key) =
            mixnode_handler_with(ReplayProtectionBloomfilters::new_disabled()).await;

        send_twice(&mut handler, key).await;

        assert!(receiver.try_recv().is_ok());
        assert!(
            receiver.try_recv().is_ok(),
            "the node must forward the replayed copy"
        );
        let ingress = &handler.shared.metrics.mixnet.ingress;
        assert_eq!(ingress.replayed_packets_received(), 0);
    }

    // r[verify NYM-REQ-00612]
    #[tokio::test]
    async fn a_node_counts_and_cuts_a_received_packet_with_an_excessive_delay() {
        let (mut handler, mut receiver, key) =
            mixnode_handler_with(ReplayProtectionBloomfilters::new_disabled()).await;

        handler
            .handle_received_nym_packet(packet_for(key, Duration::from_secs(60)))
            .await;

        let forwarded = receiver.try_recv().expect("nothing reached the forwarder");
        let target = forwarded
            .forward_delay_target
            .expect("a forward hop has a delay");
        let after = Instant::now();
        assert!(
            target > after + Duration::from_secs(9) && target <= after + Duration::from_secs(10)
        );
        let ingress = &handler.shared.metrics.mixnet.ingress;
        assert_eq!(ingress.excessive_delay_packets(), 1);
    }

    // r[verify NYM-REQ-00612]
    #[tokio::test]
    async fn a_header_delay_below_the_cap_sets_the_release_time() {
        let (handler, mut receiver) = mixnode_handler().await;
        let now = Instant::now();
        let header_delay = Duration::from_millis(15);

        handler.handle_forward_packet(
            now,
            mix_packet(),
            Some(Delay::new_from_nanos(header_delay.as_nanos() as u64)),
            false,
            PacketTrace::Off,
        );

        let forwarded = receiver.try_recv().expect("nothing reached the forwarder");
        assert_eq!(forwarded.forward_delay_target, Some(now + header_delay));
    }

    // r[verify NYM-REQ-00612]
    #[tokio::test]
    async fn a_node_not_in_mixnode_mode_drops_forward_packets() {
        let (mut handler, mut receiver) = mixnode_handler().await;
        let delay = || {
            Some(Delay::new_from_nanos(
                Duration::from_millis(15).as_nanos() as u64
            ))
        };

        handler.handle_forward_packet(
            Instant::now(),
            mix_packet(),
            delay(),
            false,
            PacketTrace::Off,
        );
        assert!(
            receiver.try_recv().is_ok(),
            "in mixnode mode, the node must forward the packet"
        );

        handler
            .shared
            .processing_config
            .forward_hop_processing_enabled = false;
        handler.handle_forward_packet(
            Instant::now(),
            mix_packet(),
            delay(),
            false,
            PacketTrace::Off,
        );
        assert!(receiver.try_recv().is_err());
    }

    // r[verify NYM-REQ-00613]
    #[tokio::test]
    async fn the_egress_forwards_a_split_ack_with_no_delay() {
        let (handler, mut receiver) = mixnode_handler().await;

        handler
            .shared
            .forward_ack_packet(Some(mix_packet()), PacketTrace::Off);

        let forwarded = receiver.try_recv().expect("no ack reached the forwarder");
        assert!(forwarded.forward_delay_target.is_none());
    }

    // r[verify NYM-REQ-00603]
    #[tokio::test]
    async fn a_packet_to_the_drop_address_is_discarded_and_its_ack_forwarded() {
        let (mut handler, mut receiver) = mixnode_handler().await;
        handler
            .shared
            .processing_config
            .final_hop_processing_enabled = true;
        let packet = ProcessedFinalHop {
            destination: DestinationAddressBytes::from_bytes(DESTINATION_TO_DROP_PACKETS_BYTES),
            forward_ack: Some(mix_packet()),
            message: b"cover".to_vec(),
        };

        handler
            .handle_final_hop(packet, false, PacketTrace::Off)
            .await;

        assert!(receiver.try_recv().is_ok(), "the ack must be forwarded");
        let egress = &handler.shared.metrics.mixnet.egress;
        assert_eq!(egress.disk_persisted_packets(), 0);
        // an ordinary packet for an unknown client raises this count, so 0 shows that the handler
        // took the packet as cover
        assert_eq!(egress.unknown_recipient_dropped_packets(), 0);
    }

    #[test]
    fn no_flush_deadline_when_nothing_pending() {
        let pending = PendingReplayCheckPackets::new();
        assert!(pending.flush_deadline(Duration::from_millis(50)).is_none());
    }

    #[test]
    fn idle_deadline_disabled_when_timeout_zero() {
        assert!(idle_deadline(Instant::now(), Duration::ZERO).is_none());
    }

    #[test]
    fn idle_deadline_is_last_activity_plus_timeout() {
        let now = Instant::now();
        let timeout = Duration::from_secs(300);
        assert_eq!(idle_deadline(now, timeout), Some(now + timeout));
    }

    #[test]
    fn flush_deadline_is_batch_start_plus_deferral() {
        let key = PrivateKey::random();
        let mut pending = PendingReplayCheckPackets::new();

        let batch_start = Instant::now();
        // the trace is irrelevant to flush scheduling
        pending.push(batch_start, pending_packet(&key), PacketTrace::Off);

        let deferral = Duration::from_millis(50);
        assert_eq!(
            pending.flush_deadline(deferral),
            Some(batch_start + deferral)
        );
    }
}
