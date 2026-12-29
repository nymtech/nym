// Copyright 2025 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Stream multiplexing for `MixnetClient`.
//!
//! A [`MixnetStream`] is a byte channel (`AsyncRead + AsyncWrite`) to a
//! remote peer, identified by a [`StreamId`]. A single `MixnetClient`
//! can hold many streams to different peers concurrently.
//!
//! A background router task reads the client's `reconstructed_receiver`,
//! parses the stream header, and dispatches each payload to the right
//! stream's channel (or to the listener for `Open` messages).
//!
//! See the [tutorial](https://nymtech.net/docs/developers/rust/stream/tutorial)
//! for a step-by-step walkthrough.
//!
#![doc = include_str!("ARCHITECTURE.md")]

mod mixnet_stream;
pub(crate) mod protocol;

pub use mixnet_stream::MixnetStream;
use nym_topology::NymTopologyError;
pub use protocol::StreamId;

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;

use futures::{FutureExt, StreamExt};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;
use tracing::{trace, warn};

use nym_client_core::client::base_client::ClientInput;
use nym_client_core::client::inbound_messages::InputMessage;
use nym_client_core::client::received_buffer::ReconstructedMessagesReceiver;
use nym_sphinx::addressing::clients::Recipient;
use nym_sphinx::anonymous_replies::requests::AnonymousSenderTag;
use nym_sphinx::params::PacketType;
use nym_task::connections::TransmissionLane;

use nym_lp_data::packet::frame::SphinxStreamMsgType;
use protocol::{decode_stream_message, encode_stream_message};

use crate::mixnet::native_client::MixnetClient;
use crate::{Error, Result};

/// Maximum interval between stale-stream checks. The actual check interval
/// is `min(idle_timeout, MAX_CLEANUP_INTERVAL)` so that short idle timeouts
/// are respected promptly rather than waiting up to 60 s for the next sweep.
pub(crate) const MAX_CLEANUP_INTERVAL: Duration = Duration::from_secs(10);

/// Default interval between keepalive pings on an idle outbound stream.
/// Streams with inbound traffic inside the interval are never pinged.
pub(crate) const DEFAULT_PING_INTERVAL: Duration = Duration::from_secs(60);

/// Default number of consecutive unanswered pings before an armed stream
/// fails with [`StreamFailure::PeerUnresponsive`].
pub(crate) const DEFAULT_MISSED_PONGS_THRESHOLD: u32 = 3;

/// Reply SURBs attached to each keepalive ping: more than the single SURB
/// the pong consumes, so an idle stream does not deplete the peer's pool,
/// and few enough to keep the ping a single Sphinx packet.
pub(crate) const PING_SURBS: u32 = 2;
/// A stream failure, sent through the data channel so it arrives in
/// order with the data around it. `recv()` returns it once and keeps
/// delivering later messages; `AsyncRead` fails the stream for good.
#[derive(Debug, Clone, Copy)]
pub(crate) enum StreamFailure {
    /// The stream skipped past missing messages: the reorder buffer
    /// overflowed, or a gap outlasted the gap timeout.
    DataLoss,
    /// The peer stopped answering keepalive pings.
    PeerUnresponsive,
}

impl StreamFailure {
    pub(crate) fn as_io_error(self) -> std::io::Error {
        match self {
            StreamFailure::DataLoss => std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "stream data lost: skipped missing messages (reorder buffer overflow or gap timeout)",
            ),
            StreamFailure::PeerUnresponsive => std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "stream peer unresponsive: keepalive pings unanswered",
            ),
        }
    }
}

/// Where liveness frames for a stream are sent. Outbound streams address
/// the peer directly; inbound streams reply through the dialer's SURBs.
#[derive(Clone)]
pub(crate) enum StreamPeer {
    Address(Box<Recipient>),
    SenderTag(AnonymousSenderTag),
}

/// Per-stream state stored in the routing table.
///
/// Reorder buffer uses the same BTreeMap pattern as `OrderedMessageBuffer`
/// (`common/socks5/ordered-buffer/`) but drains per-message instead of
/// concatenating, so `recv()` preserves message boundaries.
struct StreamEntry {
    sender: mpsc::UnboundedSender<Result<Vec<u8>, StreamFailure>>,
    last_activity: Instant,
    next_seq: u32,
    pending: BTreeMap<u32, Vec<u8>>,
    /// Total payload bytes in `pending`; makes the overflow check O(1).
    pending_bytes: usize,
    /// How long later frames may wait behind a missing `next_seq` before
    /// it is skipped. `None` (the default) keeps strict ordering; message
    /// streams that tolerate loss, like the IPR tunnel, set it.
    gap_timeout: Option<Duration>,
    /// When each frame in `pending` arrived. Only tracked while
    /// `gap_timeout` is set.
    arrived: BTreeMap<u32, Instant>,

    /// Flips to true when the peer acknowledges the stream (or, for
    /// inbound streams, when we accept it ourselves).
    established_tx: watch::Sender<bool>,
    /// Destination for pings and pongs. `None` in unit tests only.
    peer: Option<StreamPeer>,
    /// True once the stream is treated as live: an OpenAck, Ping, or Pong
    /// arrived from the peer, or (inbound only) we accepted the stream
    /// ourselves. Keepalive acts only on armed streams: an unarmed stream
    /// is never pinged and never fails.
    ///
    /// This is a deliberate scope decision, not a missing case. A peer
    /// that never sends a liveness frame is either an old SDK or a server
    /// that tunnels a different protocol over the stream (the IP packet
    /// routers), and this module leaves its liveness to the consumer
    /// driving that traffic. Confining keepalive to armed streams is what
    /// lets the IPR path stay untouched with no per-caller opt-out.
    armed: bool,
    /// Nonce of the ping awaiting a pong. One nonce per outage: re-pings
    /// repeat it so a pong slower than the ping interval still matches.
    outstanding_nonce: Option<u32>,
    /// Consecutive sent pings that went a full interval without any response.
    missed_pongs: u32,
    /// When the outstanding ping actually left the client; `None` while a
    /// reserved nonce is still waiting for space on the input channel.
    last_ping_sent: Option<Instant>,
    /// Set at the miss threshold on an armed stream whose peer went silent,
    /// to stop further pinging. Cleared when the peer shows life again (a
    /// pong or inbound data), so keepalive resumes.
    ping_stopped: bool,
}

impl StreamEntry {
    /// Flush the contiguous prefix of `pending` to the stream's channel.
    /// Returns true if the receiver has been dropped.
    fn drain_ready(&mut self) -> bool {
        while let Some(msg) = self.pending.remove(&self.next_seq) {
            self.pending_bytes -= msg.len();
            self.arrived.remove(&self.next_seq);
            if self.sender.send(Ok(msg)).is_err() {
                return true;
            }
            self.next_seq += 1;
        }
        false
    }

    /// Gap timeout: a lost frame never arrives. Every buffered frame waits
    /// behind the missing `next_seq`, so it has been missing at least since
    /// the oldest of them arrived. Once that is the timeout, skip to the
    /// lowest buffered seq and report the loss in-band, then check the next
    /// gap, so a burst of losses is skipped in one pass. Checked as frames
    /// arrive and at [`Self::gap_deadline`].
    /// Returns true if the receiver has been dropped.
    fn skip_expired_gaps(&mut self, stream_id: &StreamId) -> bool {
        let Some(timeout) = self.gap_timeout else {
            return false;
        };
        while let Some(lowest) = self
            .pending
            .keys()
            .next()
            .copied()
            .filter(|&lowest| lowest > self.next_seq)
        {
            let waited = self
                .arrived
                .values()
                .min()
                .map_or(Duration::ZERO, |arrived| arrived.elapsed());
            if waited < timeout {
                break;
            }
            warn!(
                "Stream {stream_id}: seq {} missing while later frames waited {waited:?}, \
                 skipping to {lowest} ({} messages pending)",
                self.next_seq,
                self.pending.len()
            );
            let _ = self.sender.send(Err(StreamFailure::DataLoss));
            self.next_seq = lowest;
            if self.drain_ready() {
                return true;
            }
        }
        false
    }

    /// When the current gap reaches the gap timeout. `None` without a gap
    /// or without a gap timeout.
    fn gap_deadline(&self) -> Option<Instant> {
        Some(*self.arrived.values().min()? + self.gap_timeout?)
    }

    /// Record proof of life from the peer: resolve `wait_established`,
    /// refresh the idle clock, and clear keepalive miss tracking so an armed
    /// stream that had given up resumes pinging. `arm` marks the stream as
    /// speaking the liveness extension (an OpenAck, Ping, or Pong); inbound
    /// Data proves acceptance but does not arm, so it passes `false`. The
    /// watch only fires on the first false-to-true edge; later frames on an
    /// established stream must not wake watchers for nothing.
    fn record_life(&mut self, arm: bool) {
        if !*self.established_tx.borrow() {
            let _ = self.established_tx.send(true);
        }
        self.last_activity = Instant::now();
        self.outstanding_nonce = None;
        self.last_ping_sent = None;
        self.missed_pongs = 0;
        if arm {
            self.armed = true;
        }
        if self.armed {
            self.ping_stopped = false;
        }
    }
}

/// The mixnet routes every message independently, so a stream's first `Data`
/// frames can overtake the `Open` that creates the stream and arrive before
/// the stream is registered. Such orphan frames are buffered briefly and
/// drained into the stream's reorder buffer on registration, instead of
/// being silently dropped.
struct OrphanEntry {
    first_seen: Instant,
    pending: BTreeMap<u32, Vec<u8>>,
}

/// How long orphan frames are kept while waiting for their stream to be
/// registered. The Open/Data race window is milliseconds wide; anything
/// older belongs to a stream that will never be accepted. (The cleanup
/// sweep runs every [`MAX_CLEANUP_INTERVAL`], so effective retention is
/// up to `ORPHAN_TTL + MAX_CLEANUP_INTERVAL`.)
const ORPHAN_TTL: Duration = Duration::from_secs(5);
/// Maximum number of distinct unregistered streams to buffer frames for.
const MAX_ORPHAN_STREAMS: usize = 64;
/// Maximum frames buffered per orphan stream.
const MAX_ORPHAN_MESSAGES: usize = 32;

/// Maximum bytes of out-of-order messages buffered per stream before we
/// skip ahead. Without this cap, a malicious sender that deliberately skips
/// a sequence number (e.g. never sends seq 1) could cause the buffer to
/// grow indefinitely while the drain loop waits for the missing seq.
/// The idle timeout only reaps *inactive* streams, so an actively-sending
/// attacker would bypass it.
///
/// Sized so a late frame with a retransmit in flight cannot trip it:
/// 8 MiB is minutes of buffering at per-tunnel throughput, against
/// second-scale retransmits. A skip means real loss, and a skip fails
/// the stream (see [`StreamFailure`]).
const MAX_REORDER_BUFFER_BYTES: usize = 8 * 1024 * 1024;
/// Queued message batches the router handles when the gap timer fires, before
/// it skips the gaps still overdue: a late frame among them can fill its gap,
/// and steady traffic can't hold the skip off.
const MAX_BATCHES_BEFORE_GAP_SKIP: usize = 64;

/// The stream and orphan-frame tables, always locked together.
struct StreamMapInner {
    streams: HashMap<StreamId, StreamEntry>,
    orphans: HashMap<StreamId, OrphanEntry>,
}

/// The shared stream routing table.
///
/// Wraps the map of active streams behind an async mutex with focused
/// methods so callers never touch the lock directly.
#[derive(Clone)]
pub(crate) struct StreamMap {
    inner: Arc<tokio::sync::Mutex<StreamMapInner>>,
}

impl StreamMap {
    fn new() -> Self {
        Self {
            inner: Arc::new(tokio::sync::Mutex::new(StreamMapInner {
                streams: HashMap::new(),
                orphans: HashMap::new(),
            })),
        }
    }

    /// Register a new stream, returning the receiver ends of its data and
    /// established channels. Any orphan frames that arrived before
    /// registration are drained into the stream immediately. Returns `None`
    /// if a stream with this id is already active (a duplicate `Open`):
    /// replacing the existing entry would close its reader and let the old
    /// handle's `Drop` deregister the replacement.
    async fn register_stream(
        &self,
        stream_id: StreamId,
        peer: Option<StreamPeer>,
    ) -> Option<(
        mpsc::UnboundedReceiver<Result<Vec<u8>, StreamFailure>>,
        watch::Receiver<bool>,
    )> {
        let (tx, rx) = mpsc::unbounded_channel();
        let (established_tx, established_rx) = watch::channel(false);
        let mut inner = self.inner.lock().await;
        if inner.streams.contains_key(&stream_id) {
            return None;
        }
        let pending = inner
            .orphans
            .remove(&stream_id)
            .map(|orphan| orphan.pending)
            .unwrap_or_default();
        let pending_bytes = pending.values().map(Vec::len).sum();
        let mut entry = StreamEntry {
            sender: tx,
            last_activity: Instant::now(),
            next_seq: 0,
            pending,
            pending_bytes,
            gap_timeout: None,
            arrived: BTreeMap::new(),
            established_tx,
            peer,
            armed: false,
            outstanding_nonce: None,
            missed_pongs: 0,
            last_ping_sent: None,
            ping_stopped: false,
        };
        // The receiver cannot have been dropped yet - we still hold it.
        entry.drain_ready();
        inner.streams.insert(stream_id, entry);
        Some((rx, established_rx))
    }

    /// Mark a stream established and armed: an OpenAck arrived (outbound),
    /// or we accepted the stream ourselves (inbound). Unknown ids are
    /// ignored; acks carry no data worth orphan-buffering.
    async fn mark_established(&self, stream_id: &StreamId) {
        let mut inner = self.inner.lock().await;
        if let Some(entry) = inner.streams.get_mut(stream_id) {
            // Pings sent before the peer had the stream registered can never
            // be answered, so arming here also clears any miss tracking.
            entry.record_life(true);
        }
    }

    /// Handle an inbound keepalive ping. Returns the reply destination for
    /// the pong, or `None` for unknown streams: silence tells the peer the
    /// stream is gone. A ping also proves the peer speaks the liveness
    /// extension and counts as establishment.
    async fn on_ping(&self, stream_id: &StreamId) -> Option<StreamPeer> {
        let mut inner = self.inner.lock().await;
        let entry = inner.streams.get_mut(stream_id)?;
        entry.record_life(true);
        entry.peer.clone()
    }

    /// Handle a pong. Only the outstanding nonce counts: stale or unknown
    /// nonces are ignored so a replayed pong cannot mask a dead peer.
    async fn on_pong(&self, stream_id: &StreamId, nonce: u32) {
        let mut inner = self.inner.lock().await;
        let Some(entry) = inner.streams.get_mut(stream_id) else {
            return;
        };
        if entry.outstanding_nonce != Some(nonce) {
            trace!("Stream {stream_id}: ignoring pong with stale nonce {nonce}");
            return;
        }
        entry.record_life(true);
    }

    /// Instant of the most recent inbound frame for a stream, or `None` if
    /// the stream is no longer registered.
    async fn last_activity(&self, stream_id: &StreamId) -> Option<Instant> {
        let inner = self.inner.lock().await;
        inner
            .streams
            .get(stream_id)
            .map(|entry| entry.last_activity)
    }

    /// Set how long later frames may wait behind a missing seq before it is
    /// skipped (see `StreamEntry::gap_timeout`). No-op for an unknown stream.
    #[cfg(any(test, feature = "ipr"))]
    async fn set_gap_timeout(&self, stream_id: &StreamId, timeout: Option<Duration>) {
        if let Some(entry) = self.inner.lock().await.streams.get_mut(stream_id) {
            entry.gap_timeout = timeout;
            // Frames already buffered (e.g. orphans) are timed from now.
            let now = Instant::now();
            entry.arrived = match timeout {
                Some(_) => entry.pending.keys().map(|&seq| (seq, now)).collect(),
                None => BTreeMap::new(),
            };
        }
    }

    /// Remove a stream from the map, along with any orphan frames held for
    /// its id, so post-close stragglers cannot occupy orphan slots.
    async fn remove(&self, stream_id: &StreamId) {
        let mut inner = self.inner.lock().await;
        inner.streams.remove(stream_id);
        inner.orphans.remove(stream_id);
    }

    /// Remove a stream without awaiting: for use in `Drop` and `poll_shutdown`
    /// where we cannot `.await`. Spawns a lightweight background task.
    fn remove_background(&self, stream_id: StreamId) {
        let inner = self.inner.clone();
        tokio::spawn(async move {
            let mut inner = inner.lock().await;
            inner.streams.remove(&stream_id);
            inner.orphans.remove(&stream_id);
        });
    }

    /// Buffer a message and flush any contiguous sequence to the channel.
    /// Updates `last_activity` on success; removes the entry if the
    /// receiver has been dropped. Messages for streams that are not (yet)
    /// registered are held in the orphan buffer until registration.
    async fn send_to_stream(&self, stream_id: &StreamId, seq: u32, data: Vec<u8>) {
        let mut inner = self.inner.lock().await;
        let Some(entry) = inner.streams.get_mut(stream_id) else {
            Self::buffer_orphan(&mut inner.orphans, *stream_id, seq, data);
            return;
        };

        if seq < entry.next_seq {
            warn!(
                "Stream {stream_id}: dropping old seq {seq} (expected >= {})",
                entry.next_seq
            );
        } else {
            entry.pending_bytes += data.len();
            if let Some(replaced) = entry.pending.insert(seq, data) {
                // Duplicate seq: the replaced payload leaves the buffer.
                entry.pending_bytes -= replaced.len();
            }
            if entry.gap_timeout.is_some() {
                entry.arrived.entry(seq).or_insert_with(Instant::now);
            }
        }

        let receiver_dropped = entry.skip_expired_gaps(stream_id);

        // Over the cap: skip ahead to the lowest buffered seq and report
        // the discarded range in-band. `lowest == next_seq` means the
        // arriving frame filled the gap; everything drains below, so no
        // skip and no failure.
        if entry.pending_bytes > MAX_REORDER_BUFFER_BYTES {
            let lowest = entry
                .pending
                .keys()
                .next()
                .copied()
                .unwrap_or(entry.next_seq);
            if lowest > entry.next_seq {
                warn!(
                    "Stream {stream_id}: reorder buffer overflow ({} messages, \
                     {} bytes pending), skipping seq {} -> {lowest}",
                    entry.pending.len(),
                    entry.pending_bytes,
                    entry.next_seq
                );
                let _ = entry.sender.send(Err(StreamFailure::DataLoss));
                entry.next_seq = lowest;
            }
        }

        let receiver_dropped = receiver_dropped || entry.drain_ready();
        if receiver_dropped {
            inner.streams.remove(stream_id);
        } else {
            // Data proves the peer accepted the stream and is alive, so it
            // resolves wait_established and resumes keepalive on an armed
            // stream that had given up. It does not arm: data proves
            // nothing about the liveness extension.
            entry.record_life(false);
        }
    }

    /// Earliest gap deadline over all streams; `None` if no gap is timed.
    async fn next_gap_deadline(&self) -> Option<Instant> {
        let inner = self.inner.lock().await;
        inner
            .streams
            .values()
            .filter_map(StreamEntry::gap_deadline)
            .min()
    }

    /// Skip the gaps that have reached their stream's gap timeout. Not a
    /// sign of life from the peer, so `last_activity` stays as it is.
    async fn skip_expired_gaps(&self) {
        let mut inner = self.inner.lock().await;
        inner
            .streams
            .retain(|id, entry| !entry.skip_expired_gaps(id));
    }

    /// Keepalive sweep for outbound streams, run from the router's tick.
    /// Only armed streams are pinged: a peer that has never sent a
    /// liveness frame has not proved it speaks the extension, so it is
    /// left alone (see Arming). An armed stream idle past `ping_interval`
    /// gets a ping, sent with a non-blocking `try_send` so a congested
    /// input channel can never stall the router: a ping that does not fit
    /// is retried next tick and never counts as a miss. An outstanding
    /// nonce whose ping left the client a full interval ago is a miss. At
    /// the miss threshold the stream fails in-band with
    /// [`StreamFailure::PeerUnresponsive`].
    ///
    /// Returns the ids pinged this sweep (used by tests).
    async fn ping_sweep(
        &self,
        ping_interval: Duration,
        missed_pongs_threshold: u32,
        client_input: &ClientInput,
        packet_type: Option<PacketType>,
    ) -> Vec<StreamId> {
        let now = Instant::now();
        let mut pinged = Vec::new();
        let mut dropped = Vec::new();
        let mut inner = self.inner.lock().await;
        for (id, entry) in inner.streams.iter_mut() {
            // Only the dialer pings. An inbound stream is registered with
            // a SenderTag peer and is skipped here; acceptor-side pings
            // would spend the dialer's SURBs on every exchange.
            let recipient = match &entry.peer {
                Some(StreamPeer::Address(recipient)) => recipient.clone(),
                _ => continue,
            };
            // Only ping a stream once it has armed. An unarmed peer has
            // never sent a liveness frame, so it may be an old SDK or a
            // server that tunnels a different protocol (the IP packet
            // routers): probing it would send frames it cannot answer.
            if !entry.armed || entry.ping_stopped {
                continue;
            }
            let last_signal = match entry.last_ping_sent {
                Some(sent) => std::cmp::max(sent, entry.last_activity),
                None => entry.last_activity,
            };
            if now.duration_since(last_signal) < ping_interval {
                continue;
            }
            // A miss requires a ping that actually left the client.
            if entry.outstanding_nonce.is_some() && entry.last_ping_sent.is_some() {
                entry.missed_pongs += 1;
                // Advance the cadence reference even when the re-ping below
                // is deferred by a full channel, so a miss is counted once
                // per ping interval, not once per (shorter) sweep tick.
                entry.last_ping_sent = Some(now);
                if entry.missed_pongs >= missed_pongs_threshold {
                    entry.ping_stopped = true;
                    warn!(
                        "Stream {id}: peer unresponsive, {} consecutive pings unanswered",
                        entry.missed_pongs
                    );
                    if entry
                        .sender
                        .send(Err(StreamFailure::PeerUnresponsive))
                        .is_err()
                    {
                        dropped.push(*id);
                    }
                    // Clear the probe state so a later resume of this stream
                    // does not inherit a stale nonce or cadence reference.
                    entry.outstanding_nonce = None;
                    entry.last_ping_sent = None;
                    continue;
                }
            }
            // One nonce per outage: re-pings repeat it, so a pong slower
            // than the ping interval still matches and clears the count.
            let nonce = *entry.outstanding_nonce.get_or_insert_with(rand::random);
            let wire = encode_stream_message(id, SphinxStreamMsgType::Ping, nonce, &[]);
            let msg = InputMessage::new_anonymous(
                *recipient,
                wire,
                PING_SURBS,
                TransmissionLane::General,
                packet_type,
            );
            if client_input.input_sender.try_send(msg).is_ok() {
                entry.last_ping_sent = Some(now);
                pinged.push(*id);
            } else {
                trace!("Stream {id}: input channel full, keepalive ping deferred");
            }
        }
        for id in dropped {
            inner.streams.remove(&id);
            inner.orphans.remove(&id);
        }
        pinged
    }

    /// Hold a frame for a stream that has not been registered yet. Bounded
    /// in three dimensions: distinct streams, frames per stream, and age
    /// (swept by [`Self::cleanup_stale`] after [`ORPHAN_TTL`]).
    fn buffer_orphan(
        orphans: &mut HashMap<StreamId, OrphanEntry>,
        stream_id: StreamId,
        seq: u32,
        data: Vec<u8>,
    ) {
        if !orphans.contains_key(&stream_id) && orphans.len() >= MAX_ORPHAN_STREAMS {
            // Evict the oldest orphan: recent frames are the ones whose
            // Open is most likely still in flight.
            if let Some(oldest) = orphans
                .iter()
                .min_by_key(|(_, orphan)| orphan.first_seen)
                .map(|(id, _)| *id)
            {
                warn!("Orphan buffer full, evicting frames for stream {oldest}");
                orphans.remove(&oldest);
            }
        }
        let entry = orphans.entry(stream_id).or_insert_with(|| OrphanEntry {
            first_seen: Instant::now(),
            pending: BTreeMap::new(),
        });
        if entry.pending.len() < MAX_ORPHAN_MESSAGES {
            trace!("Stream {stream_id}: buffering seq {seq} until registration");
            entry.pending.insert(seq, data);
        } else {
            warn!("Stream {stream_id}: orphan buffer full, dropping seq {seq}");
        }
    }

    /// Remove streams that have been idle longer than `max_idle`, and orphan
    /// frames whose stream was never registered within [`ORPHAN_TTL`].
    async fn cleanup_stale(&self, max_idle: Duration) {
        let now = Instant::now();
        let mut inner = self.inner.lock().await;
        inner.streams.retain(|id, entry| {
            let stale = now.duration_since(entry.last_activity) >= max_idle;
            if stale {
                trace!("Cleaning up stale stream {id} (idle > {max_idle:?})");
            }
            !stale
        });
        inner.orphans.retain(|id, orphan| {
            let stale = now.duration_since(orphan.first_seen) >= ORPHAN_TTL;
            if stale {
                trace!("Cleaning up orphan frames for never-registered stream {id}");
            }
            !stale
        });
    }
}

/// Delivered to the listener when a remote peer opens a new stream.
struct InboundOpen {
    stream_id: StreamId,
    sender_tag: Option<AnonymousSenderTag>,
    initial_data: Vec<u8>,
}

/// Owns the router task and the shared state for all streams on a client.
/// The router is a background task that reads reconstructed messages from the
/// mixnet, decodes the stream header, and dispatches each payload to the
/// correct stream's channel (or to the listener for new `Open` messages).
pub(crate) struct StreamState {
    streams: StreamMap,
    listener_rx: Option<mpsc::UnboundedReceiver<InboundOpen>>,
    shutdown: CancellationToken,
    _router_handle: tokio::task::JoinHandle<()>,
}

impl Drop for StreamState {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

/// Accepts inbound streams opened by remote peers.
///
/// Created via [`MixnetClient::listener`]. Each `accept()` returns a
/// `MixnetStream` ready for reading and writing.
///
/// Only one `MixnetListener` can exist per client; a second call to
/// `listener()` returns [`Error::ListenerAlreadyTaken`].
pub struct MixnetListener {
    inbound_rx: mpsc::UnboundedReceiver<InboundOpen>,
    client_input: ClientInput,
    packet_type: Option<PacketType>,
    streams: StreamMap,
}

impl MixnetListener {
    /// Wait for a remote peer to open a stream.
    ///
    /// Returns `None` if the router has shut down.
    ///
    /// # Cancel safety
    ///
    /// This method is cancel safe. If cancelled before a stream arrives,
    /// the pending `Open` message remains in the channel for the next call.
    pub async fn accept(&mut self) -> Option<MixnetStream> {
        loop {
            let req = self.inbound_rx.recv().await?;

            let sender_tag = match req.sender_tag {
                Some(tag) => tag,
                None => {
                    warn!(
                        "Listener: Open for {} has no sender_tag, skipping",
                        req.stream_id
                    );
                    continue;
                }
            };

            let Some((rx, established_rx)) = self
                .streams
                .register_stream(req.stream_id, Some(StreamPeer::SenderTag(sender_tag)))
                .await
            else {
                warn!(
                    "Listener: duplicate Open for active stream {}, ignoring",
                    req.stream_id
                );
                continue;
            };

            // We are the accepting side, so the stream is established by
            // construction; this also lets `wait_established` on the
            // returned handle resolve immediately.
            self.streams.mark_established(&req.stream_id).await;

            // Best-effort ack: costs one of the dialer's SURBs and tells it
            // someone is listening. The stream works without it, so a
            // failed send (for example a dialer that attached no SURBs)
            // must not lose the stream.
            let ack = encode_stream_message(&req.stream_id, SphinxStreamMsgType::OpenAck, 0, &[]);
            let ack_msg = InputMessage::new_reply(
                sender_tag,
                ack,
                TransmissionLane::General,
                self.packet_type,
            );
            // Non-blocking: accept() must not park behind unrelated
            // application writes on the bounded input channel for an ack
            // the protocol treats as optional.
            if self.client_input.input_sender.try_send(ack_msg).is_err() {
                warn!(
                    "Stream {}: could not send OpenAck (channel busy or closed)",
                    req.stream_id
                );
            }

            return Some(MixnetStream::new_inbound(
                req.stream_id,
                sender_tag,
                self.client_input.clone(),
                self.packet_type,
                self.streams.clone(),
                rx,
                established_rx,
                req.initial_data,
            ));
        }
    }
}

/// Background loop that demuxes incoming mixnet messages into per-stream channels.
#[allow(clippy::too_many_arguments)]
async fn run_router(
    mut reconstructed_rx: ReconstructedMessagesReceiver,
    streams: StreamMap,
    listener_tx: mpsc::UnboundedSender<InboundOpen>,
    shutdown: CancellationToken,
    idle_timeout: Duration,
    client_input: ClientInput,
    packet_type: Option<PacketType>,
) {
    let check_every = std::cmp::min(idle_timeout, MAX_CLEANUP_INTERVAL);
    let mut cleanup_interval = tokio::time::interval(check_every);
    cleanup_interval.tick().await; // consume the immediate first tick

    loop {
        let gap_deadline = streams.next_gap_deadline().await;
        let mut gap_due = false;
        let messages = tokio::select! {
            _ = shutdown.cancelled() => break,
            _ = cleanup_interval.tick() => {
                streams.cleanup_stale(idle_timeout).await;
                streams
                    .ping_sweep(
                        DEFAULT_PING_INTERVAL,
                        DEFAULT_MISSED_PONGS_THRESHOLD,
                        &client_input,
                        packet_type,
                    )
                    .await;
                continue;
            }
            msg = reconstructed_rx.next() => match msg {
                Some(messages) => messages,
                None => break,
            },
            // The expression is evaluated even while the branch is off.
            _ = tokio::time::sleep_until(gap_deadline.unwrap_or_else(Instant::now)),
                if gap_deadline.is_some() =>
            {
                // Messages already queued go first: one may fill the gap.
                gap_due = true;
                let mut queued = Vec::new();
                for _ in 0..MAX_BATCHES_BEFORE_GAP_SKIP {
                    let Some(Some(messages)) = reconstructed_rx.next().now_or_never() else {
                        break;
                    };
                    queued.extend(messages);
                }
                queued
            }
        };

        for msg in messages {
            let Some(frame) = decode_stream_message(&msg.message) else {
                trace!(
                    "Router: non-stream message ({} bytes), dropping",
                    msg.message.len()
                );
                continue;
            };

            let stream_id = frame.stream_id;
            match frame.msg_type {
                SphinxStreamMsgType::Open => {
                    let _ = listener_tx.send(InboundOpen {
                        stream_id,
                        sender_tag: msg.sender_tag,
                        initial_data: frame.data.to_vec(),
                    });
                }
                SphinxStreamMsgType::Data => {
                    streams
                        .send_to_stream(&stream_id, frame.sequence_num, frame.data.to_vec())
                        .await;
                }
                SphinxStreamMsgType::OpenAck => {
                    streams.mark_established(&stream_id).await;
                }
                SphinxStreamMsgType::Ping => {
                    let Some(peer) = streams.on_ping(&stream_id).await else {
                        trace!("Router: ping for unknown stream {stream_id}, dropping");
                        continue;
                    };
                    let wire = encode_stream_message(
                        &stream_id,
                        SphinxStreamMsgType::Pong,
                        frame.sequence_num,
                        &[],
                    );
                    let reply = match peer {
                        StreamPeer::SenderTag(tag) => InputMessage::new_reply(
                            tag,
                            wire,
                            TransmissionLane::General,
                            packet_type,
                        ),
                        StreamPeer::Address(recipient) => InputMessage::new_anonymous(
                            *recipient,
                            wire,
                            0,
                            TransmissionLane::General,
                            packet_type,
                        ),
                    };
                    // Non-blocking: a full input channel must not stall the
                    // demux loop. A dropped pong just means the peer
                    // re-pings next interval.
                    if client_input.input_sender.try_send(reply).is_err() {
                        trace!("Stream {stream_id}: input channel full, pong dropped");
                    }
                }
                SphinxStreamMsgType::Pong => {
                    streams.on_pong(&stream_id, frame.sequence_num).await;
                }
            }
        }

        if gap_due {
            streams.skip_expired_gaps().await;
        }
    }
}

/// Lazily initialise the stream subsystem and router on first use.
fn ensure_init(client: &mut MixnetClient) -> Result<&mut StreamState> {
    if client.streams.is_none() {
        let real_rx = client
            .legacy_mut()
            .reconstructed_receiver
            .take()
            .ok_or(Error::StreamInitFailure)?;

        // Set after take() succeeds so we don't leave the client in a
        // broken state (stream_mode=true but no router) on failure.
        client.stream_mode.store(true, Ordering::SeqCst);

        let streams = StreamMap::new();
        let (listener_tx, listener_rx) = mpsc::unbounded_channel();
        let shutdown = CancellationToken::new();

        let router_handle = tokio::spawn(run_router(
            real_rx,
            streams.clone(),
            listener_tx,
            shutdown.clone(),
            client.stream_idle_timeout,
            client.legacy().client_input.clone(),
            client.packet_type,
        ));

        client.streams = Some(StreamState {
            streams,
            listener_rx: Some(listener_rx),
            shutdown,
            _router_handle: router_handle,
        });
    }
    client.streams.as_mut().ok_or(Error::StreamInitFailure)
}

/// Open a stream to a remote peer.
pub(crate) async fn open_stream(
    client: &mut MixnetClient,
    recipient: Recipient,
    reply_surbs: u32,
) -> Result<MixnetStream> {
    // Fail at dial time if the recipient's gateway is not in topology;
    // otherwise the Open dies in the send task with only a warn log. The
    // empty check separates "our view is gone" from "unknown gateway".
    {
        client
            .legacy()
            .client_state
            .topology_accessor
            .current_route_provider()
            .ok_or(NymTopologyError::EmptyNetworkTopology)
            .and_then(|topology| topology.egress_by_identity(recipient.gateway()).map(|_| ()))
    }
    .map_err(|source| Error::UnroutableRecipient {
        recipient: Box::new(recipient),
        source,
    })?;

    let streams = ensure_init(client)?.streams.clone();

    // Register as an outbound peer so the keepalive sweep can address
    // pings here. The stream only actually pings once it arms (the peer
    // proves it speaks the liveness extension by answering), so a peer
    // that never sends OpenAck/Ping/Pong is registered but never pinged.
    let peer = Some(StreamPeer::Address(Box::new(recipient)));

    // Random ids make collisions vanishingly unlikely, but regenerate on
    // the off chance rather than clobbering an active stream.
    let (stream_id, rx, established_rx) = loop {
        let stream_id = StreamId::random();
        if let Some((rx, established_rx)) = streams.register_stream(stream_id, peer.clone()).await {
            break (stream_id, rx, established_rx);
        }
    };

    // Open message with seq=0. The receiver's reorder buffer starts at
    // next_seq=0 so this could later carry an initial seq to resume a
    // dropped stream from where it left off. The reply SURBs attached here
    // also prepay the OpenAck; Data frames attach the same count.
    let wire = encode_stream_message(&stream_id, SphinxStreamMsgType::Open, 0, &[]);
    let msg = InputMessage::new_anonymous(
        recipient,
        wire,
        reply_surbs,
        TransmissionLane::General,
        client.packet_type,
    );
    if (client.legacy().client_input.send(msg).await).is_err() {
        streams.remove(&stream_id).await;
        return Err(Error::MessageSendingFailure);
    }

    Ok(MixnetStream::new_outbound(
        stream_id,
        recipient,
        reply_surbs,
        client.legacy().client_input.clone(),
        client.packet_type,
        streams,
        rx,
        established_rx,
    ))
}

/// Create a listener that accepts inbound streams. Can only be called once.
pub(crate) fn listener(client: &mut MixnetClient) -> Result<MixnetListener> {
    let state = ensure_init(client)?;
    let listener_rx = state
        .listener_rx
        .take()
        .ok_or(Error::ListenerAlreadyTaken)?;
    let streams = state.streams.clone();

    Ok(MixnetListener {
        inbound_rx: listener_rx,
        client_input: client.legacy().client_input.clone(),
        packet_type: client.packet_type,
        streams,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use nym_sphinx::receiver::ReconstructedMessage;

    /// Register a stream with no liveness peer and return just the data
    /// receiver: what most reorder-buffer tests care about.
    async fn register(
        map: &StreamMap,
        id: StreamId,
    ) -> mpsc::UnboundedReceiver<Result<Vec<u8>, StreamFailure>> {
        map.register_stream(id, None)
            .await
            .expect("fresh stream id")
            .0
    }

    /// Any well-formed address serves: sweeps only carry it back out.
    fn test_recipient() -> Recipient {
        Recipient::try_from_base58_string(
            "D1rrpsysCGCYXy9saP8y3kmNpGtJZUXN9SvFoUcqAsM9.9Ssso1ea5NfkbMASdiseDSjTN1fSWda5SgEVjdSN4CvV@GJqd3ZxpXWSNxTfx7B1pPtswpetH4LnJdFeLeuY5KUuN",
        )
        .expect("valid test address")
    }

    fn peer_address() -> Option<StreamPeer> {
        Some(StreamPeer::Address(Box::new(test_recipient())))
    }

    /// A [`ClientInput`] whose input channel has the given capacity,
    /// plus the receiver that keeps sends succeeding. The unrelated
    /// request/connection receivers are leaked (test-only) so their
    /// channels stay open without naming crate-private types.
    fn test_client_input(
        capacity: usize,
    ) -> (ClientInput, tokio::sync::mpsc::Receiver<InputMessage>) {
        let (input_tx, input_rx) = tokio::sync::mpsc::channel(capacity);
        let (request_tx, request_rx) = tokio::sync::mpsc::channel(1);
        std::mem::forget(request_rx);
        let (connection_tx, connection_rx) = futures::channel::mpsc::unbounded();
        std::mem::forget(connection_rx);
        (
            ClientInput {
                connection_command_sender: connection_tx,
                input_sender: input_tx,
                client_request_sender: request_tx,
            },
            input_rx,
        )
    }

    /// Register an outbound stream and arm it, as an OpenAck would: the
    /// common setup for a keepalive test that then drives `ping_sweep`.
    /// Returns the id, the data receiver, the client input handle, and its
    /// channel receiver; `capacity` sizes the input channel.
    async fn armed_stream(
        map: &StreamMap,
        capacity: usize,
    ) -> (
        StreamId,
        mpsc::UnboundedReceiver<Result<Vec<u8>, StreamFailure>>,
        ClientInput,
        tokio::sync::mpsc::Receiver<InputMessage>,
    ) {
        let (input, input_rx) = test_client_input(capacity);
        let id = StreamId::random();
        let (rx, _est) = map
            .register_stream(id, peer_address())
            .await
            .expect("fresh stream id");
        map.mark_established(&id).await;
        (id, rx, input, input_rx)
    }

    #[tokio::test(start_paused = true)]
    async fn cleanup_stale_removes_idle_streams() {
        let map = StreamMap::new();
        let timeout = Duration::from_secs(10);

        // Register two streams
        let _rx_a = register(&map, StreamId::random()).await;
        let _rx_b = register(&map, StreamId::random()).await;

        // Advance time past the timeout
        tokio::time::advance(timeout + Duration::from_secs(1)).await;

        // Register a fresh stream (should survive cleanup)
        let id_c = StreamId::random();
        let _rx_c = register(&map, id_c).await;

        map.cleanup_stale(timeout).await;

        let inner = map.inner.lock().await;
        assert_eq!(inner.streams.len(), 1);
        assert!(inner.streams.contains_key(&id_c));
    }

    #[tokio::test(start_paused = true)]
    async fn send_to_stream_updates_last_activity() {
        let map = StreamMap::new();
        let timeout = Duration::from_secs(10);
        let id = StreamId::random();

        let _rx = register(&map, id).await;

        // Advance most of the way through the timeout
        tokio::time::advance(Duration::from_secs(8)).await;

        // Activity on the stream resets its timer
        map.send_to_stream(&id, 0, vec![1, 2, 3]).await;

        // Advance past the original timeout, but only 5s since last activity
        tokio::time::advance(Duration::from_secs(5)).await;

        map.cleanup_stale(timeout).await;

        // Stream should survive: last activity was 5s ago, not 13s
        assert_eq!(map.inner.lock().await.streams.len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn cleanup_does_not_remove_active_streams() {
        let map = StreamMap::new();
        let timeout = Duration::from_secs(10);

        let id = StreamId::random();
        let _rx = register(&map, id).await;

        // Advance less than the timeout
        tokio::time::advance(Duration::from_secs(5)).await;

        map.cleanup_stale(timeout).await;

        assert_eq!(map.inner.lock().await.streams.len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn stale_orphans_are_swept() {
        let map = StreamMap::new();
        let id = StreamId::random();

        map.send_to_stream(&id, 0, vec![1]).await;

        tokio::time::advance(ORPHAN_TTL + Duration::from_secs(1)).await;
        map.cleanup_stale(Duration::from_secs(600)).await;

        // The orphan was swept: registering now delivers nothing.
        let mut rx = register(&map, id).await;
        assert!(rx.try_recv().is_err());
        assert!(map.inner.lock().await.orphans.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn orphan_streams_are_bounded_evicting_oldest() {
        let map = StreamMap::new();

        let oldest = StreamId::random();
        map.send_to_stream(&oldest, 0, vec![0]).await;
        // Later arrivals get distinct, younger timestamps.
        tokio::time::advance(Duration::from_millis(10)).await;

        for _ in 1..MAX_ORPHAN_STREAMS {
            map.send_to_stream(&StreamId::random(), 0, vec![0]).await;
        }
        tokio::time::advance(Duration::from_millis(10)).await;

        // One over capacity: the oldest orphan makes room for the newest.
        let newest = StreamId::random();
        map.send_to_stream(&newest, 0, vec![7]).await;

        let inner = map.inner.lock().await;
        assert_eq!(inner.orphans.len(), MAX_ORPHAN_STREAMS);
        assert!(!inner.orphans.contains_key(&oldest));
        assert!(inner.orphans.contains_key(&newest));
    }

    #[tokio::test]
    async fn duplicate_registration_is_rejected_keeping_original() {
        let map = StreamMap::new();
        let id = StreamId::random();

        let mut rx = register(&map, id).await;
        // A duplicate Open for an active stream must not clobber the entry.
        assert!(map.register_stream(id, None).await.is_none());

        // The original stream still receives data.
        map.send_to_stream(&id, 0, vec![1]).await;
        assert_eq!(rx.try_recv().unwrap().unwrap(), vec![1]);
    }

    #[tokio::test]
    async fn remove_clears_orphan_entry() {
        let map = StreamMap::new();
        let id = StreamId::random();

        // A frame arriving with no registered stream creates an orphan...
        map.send_to_stream(&id, 0, vec![1]).await;
        // ...which removal must clear along with the stream itself.
        map.remove(&id).await;

        assert!(map.inner.lock().await.orphans.is_empty());
    }

    #[tokio::test]
    async fn orphan_frames_per_stream_are_bounded() {
        let map = StreamMap::new();
        let id = StreamId::random();

        for seq in 0..(MAX_ORPHAN_MESSAGES as u32 + 10) {
            map.send_to_stream(&id, seq, vec![0]).await;
        }

        let buffered = map.inner.lock().await.orphans[&id].pending.len();
        assert_eq!(buffered, MAX_ORPHAN_MESSAGES);
    }

    #[tokio::test]
    async fn out_of_order_messages_delivered_in_sequence() {
        let map = StreamMap::new();
        let id = StreamId::random();
        let mut rx = register(&map, id).await;

        // Send seq 2, 0, 1 out of order
        map.send_to_stream(&id, 2, vec![20]).await;
        map.send_to_stream(&id, 0, vec![0]).await;

        // seq 0 should be delivered now, but 2 is buffered (gap at 1)
        assert_eq!(rx.recv().await.unwrap().unwrap(), vec![0]);

        // Fill the gap: both 1 and 2 should flush
        map.send_to_stream(&id, 1, vec![10]).await;
        assert_eq!(rx.recv().await.unwrap().unwrap(), vec![10]);
        assert_eq!(rx.recv().await.unwrap().unwrap(), vec![20]);
    }

    #[tokio::test]
    async fn data_before_registration_is_buffered_until_open() {
        let map = StreamMap::new();
        let id = StreamId::random();

        // The mixnet routes every message independently, so a stream's first
        // Data frame can overtake the Open that creates it and arrive before
        // the stream is registered. It must be buffered, not dropped.
        map.send_to_stream(&id, 0, vec![42]).await;

        let mut rx = register(&map, id).await;
        assert_eq!(
            rx.try_recv()
                .expect("early data delivered on registration")
                .unwrap(),
            vec![42]
        );
    }

    #[tokio::test]
    async fn early_data_is_drained_in_sequence_on_registration() {
        let map = StreamMap::new();
        let id = StreamId::random();

        // Multiple frames arrive out of order before registration.
        map.send_to_stream(&id, 1, vec![10]).await;
        map.send_to_stream(&id, 0, vec![0]).await;

        let mut rx = register(&map, id).await;
        assert_eq!(rx.try_recv().unwrap().unwrap(), vec![0]);
        assert_eq!(rx.try_recv().unwrap().unwrap(), vec![10]);
    }

    #[tokio::test]
    async fn duplicate_seq_is_dropped() {
        let map = StreamMap::new();
        let id = StreamId::random();
        let mut rx = register(&map, id).await;

        map.send_to_stream(&id, 0, vec![0]).await;
        map.send_to_stream(&id, 0, vec![99]).await; // duplicate, dropped
        map.send_to_stream(&id, 1, vec![1]).await;

        assert_eq!(rx.recv().await.unwrap().unwrap(), vec![0]);
        assert_eq!(rx.recv().await.unwrap().unwrap(), vec![1]);
    }

    #[tokio::test]
    async fn reorder_overflow_signals_data_loss_in_order() {
        let map = StreamMap::new();
        let id = StreamId::random();
        let mut rx = register(&map, id).await;
        let chunk = MAX_REORDER_BUFFER_BYTES / 8;

        // seq 0 arrives and is delivered; seq 1 is lost in the mixnet.
        map.send_to_stream(&id, 0, vec![0]).await;

        // Frames pile up behind the gap: 2..=9 reach the cap exactly,
        // seq 10 tips the buffer over it.
        for seq in 2..=10 {
            map.send_to_stream(&id, seq, vec![1; chunk]).await;
        }

        // Reader sees the intact prefix, then the loss, then the post-gap
        // frames that the skip drained.
        assert_eq!(rx.try_recv().unwrap().unwrap(), vec![0]);
        assert!(matches!(
            rx.try_recv().unwrap(),
            Err(StreamFailure::DataLoss)
        ));
        for _ in 2..=10 {
            assert!(rx.try_recv().unwrap().is_ok());
        }
        // Outer Err: the channel is drained, not a stream failure.
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn late_gap_filler_at_capacity_is_not_data_loss() {
        let map = StreamMap::new();
        let id = StreamId::random();
        let mut rx = register(&map, id).await;
        let chunk = MAX_REORDER_BUFFER_BYTES / 8;

        // seq 0 delivered; seq 1 is late; 2..=9 fill the buffer to the cap.
        map.send_to_stream(&id, 0, vec![0]).await;
        for seq in 2..=9 {
            map.send_to_stream(&id, seq, vec![1; chunk]).await;
        }
        // The late gap-filler tips the buffer over the cap, but nothing was
        // lost: everything drains and no failure is reported.
        map.send_to_stream(&id, 1, vec![1; chunk]).await;

        assert_eq!(rx.try_recv().unwrap().unwrap(), vec![0]);
        for _ in 1..=9 {
            assert!(rx.try_recv().unwrap().is_ok());
        }
        // Outer Err: the channel is drained, not a stream failure.
        assert!(rx.try_recv().is_err());
    }

    const GAP_TIMEOUT: Duration = Duration::from_millis(1500);

    #[tokio::test(start_paused = true)]
    async fn gap_timeout_skips_a_stalled_gap() {
        let map = StreamMap::new();
        let id = StreamId::random();
        let mut rx = register(&map, id).await;
        map.set_gap_timeout(&id, Some(GAP_TIMEOUT)).await;

        // seq 1 is lost; seq 2 waits behind it.
        map.send_to_stream(&id, 0, vec![0]).await;
        map.send_to_stream(&id, 2, vec![2]).await;
        tokio::time::advance(GAP_TIMEOUT).await;
        // The next frame finds the gap older than the timeout and skips it.
        map.send_to_stream(&id, 3, vec![3]).await;

        assert_eq!(rx.try_recv().unwrap().unwrap(), vec![0]);
        assert!(matches!(
            rx.try_recv().unwrap(),
            Err(StreamFailure::DataLoss)
        ));
        assert_eq!(rx.try_recv().unwrap().unwrap(), vec![2]);
        assert_eq!(rx.try_recv().unwrap().unwrap(), vec![3]);
        assert!(rx.try_recv().is_err());

        // The lost frame turning up late is dropped, not delivered out of order.
        map.send_to_stream(&id, 1, vec![1]).await;
        assert!(rx.try_recv().is_err());
    }

    // A gap exposed by draining is timed from when the frames behind it
    // arrived, not from the next arrival.
    #[tokio::test(start_paused = true)]
    async fn gap_exposed_by_draining_is_timed_from_waiting_frames() {
        let map = StreamMap::new();
        let id = StreamId::random();
        let mut rx = register(&map, id).await;
        map.set_gap_timeout(&id, Some(GAP_TIMEOUT)).await;

        map.send_to_stream(&id, 2, vec![2]).await;
        tokio::time::advance(Duration::from_millis(1100)).await;
        // seq 0 fills the first gap; draining exposes missing seq 1. Timed
        // from exposure, the next frame would come 0.4 s too early to skip.
        map.send_to_stream(&id, 0, vec![0]).await;
        tokio::time::advance(Duration::from_millis(400)).await;
        map.send_to_stream(&id, 3, vec![3]).await;

        assert_eq!(rx.try_recv().unwrap().unwrap(), vec![0]);
        assert!(matches!(
            rx.try_recv().unwrap(),
            Err(StreamFailure::DataLoss)
        ));
        assert_eq!(rx.try_recv().unwrap().unwrap(), vec![2]);
        assert_eq!(rx.try_recv().unwrap().unwrap(), vec![3]);
        assert!(rx.try_recv().is_err());
    }

    // A burst of losses is skipped in one pass: each missing seq is timed from
    // when the frames waiting behind it arrived, not from when it reached the
    // head of the queue.
    #[tokio::test(start_paused = true)]
    async fn gap_timeout_skips_a_burst_of_gaps_at_once() {
        let map = StreamMap::new();
        let id = StreamId::random();
        let mut rx = register(&map, id).await;
        map.set_gap_timeout(&id, Some(GAP_TIMEOUT)).await;

        // seqs 1, 3 and 4 are lost.
        map.send_to_stream(&id, 0, vec![0]).await;
        map.send_to_stream(&id, 2, vec![2]).await;
        map.send_to_stream(&id, 5, vec![5]).await;
        tokio::time::advance(GAP_TIMEOUT).await;
        map.send_to_stream(&id, 6, vec![6]).await;

        assert_eq!(rx.try_recv().unwrap().unwrap(), vec![0]);
        assert!(matches!(
            rx.try_recv().unwrap(),
            Err(StreamFailure::DataLoss)
        ));
        assert_eq!(rx.try_recv().unwrap().unwrap(), vec![2]);
        assert!(matches!(
            rx.try_recv().unwrap(),
            Err(StreamFailure::DataLoss)
        ));
        assert_eq!(rx.try_recv().unwrap().unwrap(), vec![5]);
        assert_eq!(rx.try_recv().unwrap().unwrap(), vec![6]);
        assert!(rx.try_recv().is_err());
    }

    // Frames can arrive out of order: a gap is as old as the oldest frame
    // waiting behind it, not the lowest-numbered one.
    #[tokio::test(start_paused = true)]
    async fn gap_is_timed_from_the_oldest_waiting_frame() {
        let map = StreamMap::new();
        let id = StreamId::random();
        let mut rx = register(&map, id).await;
        map.set_gap_timeout(&id, Some(GAP_TIMEOUT)).await;

        map.send_to_stream(&id, 0, vec![0]).await;
        map.send_to_stream(&id, 3, vec![3]).await;
        tokio::time::advance(GAP_TIMEOUT - Duration::from_millis(100)).await;
        // seq 2 overtakes the older seq 3 in the buffer; seq 1 stays lost.
        map.send_to_stream(&id, 2, vec![2]).await;
        tokio::time::advance(Duration::from_millis(100)).await;
        map.send_to_stream(&id, 4, vec![4]).await;

        assert_eq!(rx.try_recv().unwrap().unwrap(), vec![0]);
        assert!(matches!(
            rx.try_recv().unwrap(),
            Err(StreamFailure::DataLoss)
        ));
        for seq in 2..=4 {
            assert_eq!(rx.try_recv().unwrap().unwrap(), vec![seq]);
        }
        assert!(rx.try_recv().is_err());
    }

    /// Run the real router on `map`. Returns the sender that feeds it and a
    /// guard that keeps its other channels open.
    fn spawn_router(
        map: &StreamMap,
    ) -> (
        futures::channel::mpsc::UnboundedSender<Vec<ReconstructedMessage>>,
        impl Sized,
    ) {
        let (mixnet_tx, mixnet_rx) = futures::channel::mpsc::unbounded();
        let (listener_tx, listener_rx) = mpsc::unbounded_channel();
        let (client_input, input_rx) = test_client_input(8);
        let shutdown = CancellationToken::new();
        tokio::spawn(run_router(
            mixnet_rx,
            map.clone(),
            listener_tx,
            shutdown.clone(),
            Duration::from_secs(1800),
            client_input,
            None,
        ));
        (mixnet_tx, (listener_rx, input_rx, shutdown))
    }

    fn data_frame(id: &StreamId, seq: u32) -> Vec<ReconstructedMessage> {
        vec![ReconstructedMessage {
            message: encode_stream_message(id, SphinxStreamMsgType::Data, seq, &[seq as u8]),
            sender_tag: None,
        }]
    }

    // The frame after a gap is the last of its burst: no later arrival runs
    // the gap check, so the timeout itself has to wake the reader.
    #[tokio::test(start_paused = true)]
    async fn gap_timeout_releases_the_last_frame_of_a_burst() {
        let map = StreamMap::new();
        let id = StreamId::random();
        let mut rx = register(&map, id).await;
        map.set_gap_timeout(&id, Some(GAP_TIMEOUT)).await;
        let (mixnet_tx, _guard) = spawn_router(&map);

        // seq 1 is lost; seq 2 is the last frame to arrive.
        mixnet_tx.unbounded_send(data_frame(&id, 0)).unwrap();
        mixnet_tx.unbounded_send(data_frame(&id, 2)).unwrap();
        assert_eq!(rx.recv().await.unwrap().unwrap(), vec![0]);

        let loss = tokio::time::timeout(GAP_TIMEOUT * 2, rx.recv())
            .await
            .expect("gap timeout passed, but the reader was not woken");
        assert!(matches!(loss.unwrap(), Err(StreamFailure::DataLoss)));
        assert_eq!(rx.recv().await.unwrap().unwrap(), vec![2]);
    }

    // Two timed streams: each gap is skipped at its own timeout, counted from
    // the oldest waiting frame.
    #[tokio::test(start_paused = true)]
    async fn gap_timer_follows_the_earliest_deadline() {
        let map = StreamMap::new();
        let (short, long) = (StreamId::random(), StreamId::random());
        let mut short_rx = register(&map, short).await;
        let mut long_rx = register(&map, long).await;
        map.set_gap_timeout(&short, Some(GAP_TIMEOUT)).await;
        map.set_gap_timeout(&long, Some(GAP_TIMEOUT * 3)).await;
        let (mixnet_tx, _guard) = spawn_router(&map);

        let start = Instant::now();
        mixnet_tx.unbounded_send(data_frame(&long, 1)).unwrap();
        mixnet_tx.unbounded_send(data_frame(&short, 1)).unwrap();
        // A newer frame behind the same gap does not restart its timeout.
        tokio::time::sleep(GAP_TIMEOUT / 2).await;
        mixnet_tx.unbounded_send(data_frame(&short, 2)).unwrap();

        assert!(short_rx.recv().await.unwrap().is_err());
        assert!(start.elapsed() < GAP_TIMEOUT * 5 / 4);
        assert!(long_rx.try_recv().is_err());
        assert!(long_rx.recv().await.unwrap().is_err());
        assert!(start.elapsed() >= GAP_TIMEOUT * 3);
    }

    // The timer is due, but the late frame is already queued, behind a frame
    // for another stream: it is delivered, not skipped. `select!` picks a
    // ready branch at random, hence the rounds.
    #[tokio::test(start_paused = true)]
    async fn queued_late_frame_is_delivered_before_the_gap_timer() {
        for _ in 0..64 {
            let map = StreamMap::new();
            let id = StreamId::random();
            let mut rx = register(&map, id).await;
            map.set_gap_timeout(&id, Some(GAP_TIMEOUT)).await;
            map.send_to_stream(&id, 0, vec![0]).await;
            map.send_to_stream(&id, 2, vec![2]).await;
            tokio::time::sleep(GAP_TIMEOUT * 2).await;

            // The router starts with the timer overdue and seq 1 queued.
            let (mixnet_tx, _guard) = spawn_router(&map);
            let other = data_frame(&StreamId::random(), 0);
            mixnet_tx.unbounded_send(other).unwrap();
            mixnet_tx.unbounded_send(data_frame(&id, 1)).unwrap();

            for seq in 0..=2 {
                assert_eq!(rx.recv().await.unwrap().unwrap(), vec![seq]);
            }
        }
    }

    // A backlog for another stream does not hold off an overdue gap until the
    // queue is empty.
    #[tokio::test(start_paused = true)]
    async fn gap_timer_is_not_starved_by_a_backlog() {
        const BACKLOG: u32 = 2000;
        let map = StreamMap::new();
        let (gapped, busy) = (StreamId::random(), StreamId::random());
        let mut gapped_rx = register(&map, gapped).await;
        let busy_rx = register(&map, busy).await;
        map.set_gap_timeout(&gapped, Some(GAP_TIMEOUT)).await;
        map.send_to_stream(&gapped, 1, vec![1]).await;
        tokio::time::sleep(GAP_TIMEOUT * 2).await;

        let (mixnet_tx, _guard) = spawn_router(&map);
        for seq in 0..BACKLOG {
            mixnet_tx.unbounded_send(data_frame(&busy, seq)).unwrap();
        }

        assert!(gapped_rx.recv().await.unwrap().is_err());
        assert!(busy_rx.len() < BACKLOG as usize / 2);
    }

    // The timer runs for one stream; a strictly ordered stream on the same
    // router keeps waiting for its missing frame.
    #[tokio::test(start_paused = true)]
    async fn gap_timer_leaves_strictly_ordered_streams_alone() {
        let map = StreamMap::new();
        let (tolerant, strict) = (StreamId::random(), StreamId::random());
        let mut tolerant_rx = register(&map, tolerant).await;
        let mut strict_rx = register(&map, strict).await;
        map.set_gap_timeout(&tolerant, Some(GAP_TIMEOUT)).await;
        let (mixnet_tx, _guard) = spawn_router(&map);

        for id in [&tolerant, &strict] {
            mixnet_tx.unbounded_send(data_frame(id, 0)).unwrap();
            mixnet_tx.unbounded_send(data_frame(id, 2)).unwrap();
        }
        tokio::time::sleep(Duration::from_secs(600)).await;

        assert_eq!(tolerant_rx.try_recv().unwrap().unwrap(), vec![0]);
        assert!(matches!(
            tolerant_rx.try_recv().unwrap(),
            Err(StreamFailure::DataLoss)
        ));
        assert_eq!(tolerant_rx.try_recv().unwrap().unwrap(), vec![2]);

        assert_eq!(strict_rx.try_recv().unwrap().unwrap(), vec![0]);
        assert!(strict_rx.try_recv().is_err());
        mixnet_tx.unbounded_send(data_frame(&strict, 1)).unwrap();
        for seq in 1..=2 {
            assert_eq!(strict_rx.recv().await.unwrap().unwrap(), vec![seq]);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn without_gap_timeout_a_gap_holds_later_frames() {
        let map = StreamMap::new();
        let id = StreamId::random();
        let mut rx = register(&map, id).await;

        map.send_to_stream(&id, 0, vec![0]).await;
        map.send_to_stream(&id, 2, vec![2]).await;
        tokio::time::advance(Duration::from_secs(600)).await;
        map.send_to_stream(&id, 3, vec![3]).await;

        assert_eq!(rx.try_recv().unwrap().unwrap(), vec![0]);
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn gap_timeout_restarts_for_each_gap() {
        let map = StreamMap::new();
        let id = StreamId::random();
        let mut rx = register(&map, id).await;
        map.set_gap_timeout(&id, Some(GAP_TIMEOUT)).await;

        // A gap at seq 1 fills before the timeout: no loss.
        map.send_to_stream(&id, 0, vec![0]).await;
        map.send_to_stream(&id, 2, vec![2]).await;
        tokio::time::advance(GAP_TIMEOUT / 2).await;
        map.send_to_stream(&id, 1, vec![1]).await;

        // A new gap at seq 3 gets its own timer, not the one started at seq 1.
        tokio::time::advance(GAP_TIMEOUT / 2).await;
        map.send_to_stream(&id, 4, vec![4]).await;
        tokio::time::advance(GAP_TIMEOUT / 2).await;
        map.send_to_stream(&id, 5, vec![5]).await;

        for seq in 0..=2 {
            assert_eq!(rx.try_recv().unwrap().unwrap(), vec![seq]);
        }
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn open_ack_fires_established_watch() {
        let map = StreamMap::new();
        let id = StreamId::random();
        let (_rx, mut established) = map
            .register_stream(id, None)
            .await
            .expect("fresh stream id");
        assert!(!*established.borrow());

        // What the router does on OpenAck.
        map.mark_established(&id).await;
        assert!(established.wait_for(|v| *v).await.is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn no_ack_within_timeout_leaves_stream_usable() {
        let map = StreamMap::new();
        let id = StreamId::random();
        let (mut rx, mut established) = map
            .register_stream(id, peer_address())
            .await
            .expect("fresh stream id");

        // No ack arrives: the wait times out.
        let wait = tokio::time::timeout(Duration::from_secs(15), established.wait_for(|v| *v));
        assert!(wait.await.is_err());

        // The stream still delivers data afterwards.
        map.send_to_stream(&id, 0, vec![9]).await;
        assert_eq!(rx.recv().await.unwrap().unwrap(), vec![9]);
    }

    #[tokio::test]
    async fn pings_answered_only_for_registered_streams() {
        let map = StreamMap::new();
        let id = StreamId::random();

        // Unknown stream: silence, and no orphan state.
        assert!(map.on_ping(&id).await.is_none());
        assert!(map.inner.lock().await.orphans.is_empty());

        let tag = AnonymousSenderTag::from([7u8; 16]);
        let (_rx, _est) = map
            .register_stream(id, Some(StreamPeer::SenderTag(tag)))
            .await
            .expect("fresh stream id");
        assert!(map.on_ping(&id).await.is_some());

        map.remove(&id).await;
        assert!(map.on_ping(&id).await.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn stale_pong_nonce_is_ignored() {
        let map = StreamMap::new();
        let threshold = 3;
        let (id, _rx, input, _input_rx) = armed_stream(&map, 8).await;

        tokio::time::advance(Duration::from_secs(61)).await;
        assert_eq!(
            map.ping_sweep(DEFAULT_PING_INTERVAL, threshold, &input, None)
                .await
                .len(),
            1
        );
        let nonce = map.inner.lock().await.streams[&id]
            .outstanding_nonce
            .expect("ping outstanding");

        // The wrong nonce changes nothing: a replayed pong cannot mask a
        // dead peer.
        map.on_pong(&id, nonce.wrapping_add(1)).await;
        {
            let inner = map.inner.lock().await;
            assert_eq!(inner.streams[&id].outstanding_nonce, Some(nonce));
            assert!(inner.streams[&id].armed);
        }

        // The right nonce clears the outstanding ping and arms the stream.
        map.on_pong(&id, nonce).await;
        let inner = map.inner.lock().await;
        assert_eq!(inner.streams[&id].outstanding_nonce, None);
        assert!(inner.streams[&id].armed);
    }

    #[tokio::test(start_paused = true)]
    async fn armed_stream_fails_in_band_after_threshold() {
        let map = StreamMap::new();
        let threshold = 3;
        let (id, mut rx, input, _input_rx) = armed_stream(&map, 8).await;

        // Deliver data to check it stays ordered ahead of the failure.
        map.send_to_stream(&id, 0, vec![1]).await;

        // Sweep 1 sends a fresh ping; sweeps 2-4 each count a miss. The
        // third miss reaches the threshold and fails the stream.
        for _ in 0..4 {
            tokio::time::advance(Duration::from_secs(61)).await;
            map.ping_sweep(DEFAULT_PING_INTERVAL, threshold, &input, None)
                .await;
        }

        // In order: the data, then the failure, then nothing.
        assert_eq!(rx.try_recv().unwrap().unwrap(), vec![1]);
        assert!(matches!(
            rx.try_recv().unwrap(),
            Err(StreamFailure::PeerUnresponsive)
        ));
        assert!(rx.try_recv().is_err());

        // Keepalive has stopped for this stream.
        tokio::time::advance(Duration::from_secs(61)).await;
        assert!(map
            .ping_sweep(DEFAULT_PING_INTERVAL, threshold, &input, None)
            .await
            .is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn unarmed_stream_is_never_pinged() {
        let map = StreamMap::new();
        let threshold = 3;
        let (input, _input_rx) = test_client_input(8);
        let id = StreamId::random();
        let (mut rx, _est) = map
            .register_stream(id, peer_address())
            .await
            .expect("fresh stream id");

        // The peer never sends a liveness frame, so the stream never arms.
        // Keepalive leaves it alone entirely: no pings and no failure. It
        // may be an old SDK, or a server that tunnels another protocol
        // whose liveness is the consumer's concern (see StreamEntry.armed).
        for _ in 0..4 {
            tokio::time::advance(Duration::from_secs(61)).await;
            assert!(map
                .ping_sweep(DEFAULT_PING_INTERVAL, threshold, &input, None)
                .await
                .is_empty());
        }
        assert!(rx.try_recv().is_err());

        // Inbound data establishes the stream but does not arm it, so
        // keepalive still sends nothing.
        map.send_to_stream(&id, 0, vec![1]).await;
        assert_eq!(rx.try_recv().unwrap().unwrap(), vec![1]);
        tokio::time::advance(Duration::from_secs(61)).await;
        assert!(map
            .ping_sweep(DEFAULT_PING_INTERVAL, threshold, &input, None)
            .await
            .is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn active_streams_are_not_pinged() {
        let map = StreamMap::new();
        let threshold = 3;
        let (id, _rx, input, _input_rx) = armed_stream(&map, 8).await;

        // Data arrives 30 s in: the stream is active.
        tokio::time::advance(Duration::from_secs(30)).await;
        map.send_to_stream(&id, 0, vec![1]).await;

        // 61 s since registration, but only 31 s since inbound data.
        tokio::time::advance(Duration::from_secs(31)).await;
        assert!(map
            .ping_sweep(DEFAULT_PING_INTERVAL, threshold, &input, None)
            .await
            .is_empty());

        // A full interval with nothing inbound: pinged.
        tokio::time::advance(Duration::from_secs(30)).await;
        assert_eq!(
            map.ping_sweep(DEFAULT_PING_INTERVAL, threshold, &input, None)
                .await
                .len(),
            1
        );
    }

    #[tokio::test(start_paused = true)]
    async fn inbound_data_resets_missed_pongs() {
        let map = StreamMap::new();
        let threshold = 3;
        let (id, mut rx, input, _input_rx) = armed_stream(&map, 8).await;

        // A ping goes out and two sweeps count misses.
        for _ in 0..3 {
            tokio::time::advance(Duration::from_secs(61)).await;
            map.ping_sweep(DEFAULT_PING_INTERVAL, threshold, &input, None)
                .await;
        }

        // Data arrives: proof of life clears the miss tracking.
        map.send_to_stream(&id, 0, vec![1]).await;
        {
            let inner = map.inner.lock().await;
            assert_eq!(inner.streams[&id].missed_pongs, 0);
            assert_eq!(inner.streams[&id].outstanding_nonce, None);
        }
        assert_eq!(rx.try_recv().unwrap().unwrap(), vec![1]);
    }

    #[tokio::test(start_paused = true)]
    async fn inbound_streams_are_not_pinged() {
        let map = StreamMap::new();
        let threshold = 3;
        let (input, _input_rx) = test_client_input(8);
        let tag = AnonymousSenderTag::from([7u8; 16]);
        let (_rx, _est) = map
            .register_stream(StreamId::random(), Some(StreamPeer::SenderTag(tag)))
            .await
            .expect("fresh stream id");

        // Only the dialer pings; the acceptor side stays passive.
        tokio::time::advance(Duration::from_secs(120)).await;
        assert!(map
            .ping_sweep(DEFAULT_PING_INTERVAL, threshold, &input, None)
            .await
            .is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn same_nonce_is_resent_until_answered() {
        let map = StreamMap::new();
        let threshold = 5;
        let (id, _rx, input, _input_rx) = armed_stream(&map, 8).await;

        tokio::time::advance(Duration::from_secs(61)).await;
        map.ping_sweep(DEFAULT_PING_INTERVAL, threshold, &input, None)
            .await;
        let first = map.inner.lock().await.streams[&id]
            .outstanding_nonce
            .expect("ping outstanding");

        // Two more intervals pass unanswered: misses accumulate but the
        // nonce stays the same, so a pong slower than one interval still
        // counts as proof of life.
        for _ in 0..2 {
            tokio::time::advance(Duration::from_secs(61)).await;
            map.ping_sweep(DEFAULT_PING_INTERVAL, threshold, &input, None)
                .await;
        }
        {
            let inner = map.inner.lock().await;
            assert_eq!(inner.streams[&id].outstanding_nonce, Some(first));
            assert_eq!(inner.streams[&id].missed_pongs, 2);
        }

        map.on_pong(&id, first).await;
        let inner = map.inner.lock().await;
        assert_eq!(inner.streams[&id].missed_pongs, 0);
        assert!(inner.streams[&id].armed);
    }

    #[tokio::test(start_paused = true)]
    async fn full_channel_defers_ping_without_counting_a_miss() {
        let map = StreamMap::new();
        let threshold = 3;
        let (id, _rx, input, mut input_rx) = armed_stream(&map, 1).await;

        // An application write occupies the capacity-1 input channel.
        input
            .input_sender
            .try_send(InputMessage::new_anonymous(
                test_recipient(),
                vec![0],
                0,
                TransmissionLane::General,
                None,
            ))
            .expect("channel has capacity");

        tokio::time::advance(Duration::from_secs(61)).await;
        assert!(map
            .ping_sweep(DEFAULT_PING_INTERVAL, threshold, &input, None)
            .await
            .is_empty());
        {
            let inner = map.inner.lock().await;
            // The nonce is reserved but the ping never left the client,
            // so nothing counts toward the miss threshold.
            assert!(inner.streams[&id].outstanding_nonce.is_some());
            assert!(inner.streams[&id].last_ping_sent.is_none());
            assert_eq!(inner.streams[&id].missed_pongs, 0);
        }

        // Channel drains: the next sweep retries without waiting another
        // full interval, and still counts no miss.
        input_rx.try_recv().expect("queued application write");
        assert_eq!(
            map.ping_sweep(DEFAULT_PING_INTERVAL, threshold, &input, None)
                .await
                .len(),
            1
        );
        assert_eq!(map.inner.lock().await.streams[&id].missed_pongs, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn deferred_reping_counts_one_miss_per_interval_not_per_tick() {
        let map = StreamMap::new();
        let threshold = 3;
        let (id, _rx, input, mut input_rx) = armed_stream(&map, 1).await;

        // First ping leaves the client and is drained off the channel.
        tokio::time::advance(Duration::from_secs(61)).await;
        assert_eq!(
            map.ping_sweep(DEFAULT_PING_INTERVAL, threshold, &input, None)
                .await
                .len(),
            1
        );
        input_rx.try_recv().expect("the ping");

        // The peer stays silent and an application write fills the
        // capacity-1 channel, so every re-ping is deferred. One interval
        // later counts exactly one miss.
        input
            .input_sender
            .try_send(InputMessage::new_anonymous(
                test_recipient(),
                vec![0],
                0,
                TransmissionLane::General,
                None,
            ))
            .expect("channel has capacity");
        tokio::time::advance(Duration::from_secs(61)).await;
        map.ping_sweep(DEFAULT_PING_INTERVAL, threshold, &input, None)
            .await;
        assert_eq!(map.inner.lock().await.streams[&id].missed_pongs, 1);

        // A sweep tick inside the interval must not add a miss, even though
        // the deferred re-ping never left the client. Without advancing the
        // cadence reference on a miss, this tick would count a second one.
        tokio::time::advance(Duration::from_secs(10)).await;
        map.ping_sweep(DEFAULT_PING_INTERVAL, threshold, &input, None)
            .await;
        assert_eq!(map.inner.lock().await.streams[&id].missed_pongs, 1);
    }

    #[tokio::test]
    async fn inbound_data_establishes_without_arming() {
        let map = StreamMap::new();
        let id = StreamId::random();
        let (_rx, established) = map
            .register_stream(id, peer_address())
            .await
            .expect("fresh stream id");
        assert!(!*established.borrow());

        // Data from the peer proves the stream was accepted, so
        // wait_established resolves even if the lone OpenAck was lost.
        // It proves nothing about the liveness extension, so no arming.
        map.send_to_stream(&id, 0, vec![1]).await;
        assert!(*established.borrow());
        assert!(!map.inner.lock().await.streams[&id].armed);
    }

    #[tokio::test(start_paused = true)]
    async fn armed_stream_resumes_keepalive_after_data() {
        let map = StreamMap::new();
        let threshold = 3;
        let (id, mut rx, input, _input_rx) = armed_stream(&map, 8).await;

        // Trip the threshold through a transient outage.
        for _ in 0..4 {
            tokio::time::advance(Duration::from_secs(61)).await;
            map.ping_sweep(DEFAULT_PING_INTERVAL, threshold, &input, None)
                .await;
        }
        assert!(matches!(
            rx.recv().await.unwrap(),
            Err(StreamFailure::PeerUnresponsive)
        ));

        // The peer shows life again: an armed stream gets keepalive back,
        // so a later real death is still detected at ping cadence.
        map.send_to_stream(&id, 0, vec![1]).await;
        tokio::time::advance(Duration::from_secs(61)).await;
        assert_eq!(
            map.ping_sweep(DEFAULT_PING_INTERVAL, threshold, &input, None)
                .await
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn accept_survives_open_ack_send_failure() {
        // A ClientInput whose channels are all closed: every send fails,
        // as it would for a dialer that attached no reply SURBs.
        let (input_tx, input_rx) = tokio::sync::mpsc::channel(1);
        drop(input_rx);
        let (request_tx, request_rx) = tokio::sync::mpsc::channel(1);
        drop(request_rx);
        let (connection_tx, connection_rx) = futures::channel::mpsc::unbounded();
        drop(connection_rx);
        let client_input = ClientInput {
            connection_command_sender: connection_tx,
            input_sender: input_tx,
            client_request_sender: request_tx,
        };

        let (open_tx, open_rx) = mpsc::unbounded_channel();
        let mut listener = MixnetListener {
            inbound_rx: open_rx,
            client_input,
            packet_type: None,
            streams: StreamMap::new(),
        };

        open_tx
            .send(InboundOpen {
                stream_id: StreamId::random(),
                sender_tag: Some(AnonymousSenderTag::from([7u8; 16])),
                initial_data: Vec::new(),
            })
            .expect("listener alive");

        // The ack cannot be sent, but the stream must still be returned.
        let stream = listener.accept().await;
        assert!(stream.is_some());
    }
}
