// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use std::time::Instant;

use crate::common::traits::{Transport, WireUnwrappingPipeline, WireWrappingPipeline};
use crate::{AddressedTimedData, AddressedTimedPayload, TimedPayload};
use crate::{PipelineInput, PipelinePayload};

/// Trait for splitting an incoming payload into timestamped chunks.
///
/// # Type Parameters
/// - `Opts`: Opaque per-message metadata carried by each produced [`PipelinePayload`].
///
/// # Required Methods
/// - `chunked`: Split `input` (a [`PipelinePayload`] carrying the raw bytes,
///   per-message options, and destination) into chunks of at most `chunk_size`
///   bytes. Each output [`PipelinePayload`] inherits the input's options and
///   destination and is stamped with `timestamp`, ready to be fed through the
///   rest of the pipeline.
pub trait Chunking<Opts> {
    fn chunked(
        &mut self,
        input: PipelinePayload<Opts>,
        chunk_size: usize,
        timestamp: Instant,
    ) -> Vec<PipelinePayload<Opts>>;
}

/// Trait for applying reliability encoding (e.g. SURB ACKs, retransmissions) to
/// a timed payload.
///
/// # Type Parameters
/// - `Opts`: Opaque per-message metadata carried by the [`PipelinePayload`].
///
/// # Associated Constants
/// - `OVERHEAD_SIZE`: Number of additional bytes added by the reliability scheme.
///
/// # Required Methods
/// - `reliable_encode`: Encode `input` with the reliability mechanism.  When
///   `input` is `None`, the method is still called every tick so the layer can
///   emit pending retransmissions or scheduled control packets.
pub trait Reliability<Opts> {
    const OVERHEAD_SIZE: usize;
    fn reliable_encode(
        &mut self,
        input: Option<PipelinePayload<Opts>>,
        timestamp: Instant,
    ) -> Vec<PipelinePayload<Opts>>;
}

/// Trait for framing each payload reliability emitted before it is obfuscated and encrypted,
/// e.g. writing a header in front of it or giving it what routing security needs to send it.
///
/// # Type Parameters
/// - `Opts`: Opaque per-message metadata carried by the [`PipelinePayload`].
///
/// # Associated Types
/// - `FramedOpts`: The options of a framed payload, which obfuscation and routing security take.
///
/// # Associated Constants
/// - `OVERHEAD_SIZE`: Number of additional bytes added by the framing.
///
/// # Required Methods
/// - `frame_payload`: Frame `input`, returning the payloads ready to go on at this tick. Called
///   once per payload reliability emitted, or once with `None` when it emitted none, so a payload
///   held by an earlier call can be released.
pub trait PayloadFraming<Opts> {
    type FramedOpts;
    const OVERHEAD_SIZE: usize;
    fn frame_payload(
        &mut self,
        input: Option<PipelinePayload<Opts>>,
        timestamp: Instant,
    ) -> Vec<PipelinePayload<Self::FramedOpts>>;
}

/// Trait for applying obfuscation (cover traffic, traffic shaping) to a timed payload.
///
/// When obfuscation is enabled, `obfuscate` must be called on every tick — not
/// only on ticks that carry input — so the layer can produce cover traffic on
/// schedule even when the application has nothing to send.
///
/// # Type Parameters
/// - `Opts`: Opaque per-message metadata carried by the [`PipelinePayload`].
pub trait Obfuscation<Opts> {
    /// Obfuscate `input` at the given `timestamp`.
    ///
    /// # Parameters
    /// - `input`: Payload to obfuscate, or `None` when the pipeline is ticking
    ///   with no real message available.
    /// - `timestamp`: Current timestamp.
    ///
    /// # Returns
    /// A `Vec` of obfuscated payloads, possibly empty when no packet is due to be
    /// emitted at this tick.
    fn obfuscate(
        &mut self,
        input: Option<PipelinePayload<Opts>>,
        timestamp: Instant,
    ) -> Vec<PipelinePayload<Opts>>;
}

/// Trait for applying routing-security encryption (e.g. Sphinx) to a timed payload.
///
/// # Type Parameters
/// - `Opts`: Opaque per-message metadata carried by the [`PipelinePayload`].
///
/// # Associated Constants
/// - `OVERHEAD_SIZE`: Number of additional bytes added by the encryption scheme.
/// - `NB_FRAMES`: Number of transport frames one encrypted payload expands into,
///   e.g. 2 for Sphinx.
///
/// # Required Methods
/// - `encrypt`: Encrypt `input`, using up its options; `None` when it cannot be encrypted.
pub trait RoutingSecurity<Opts> {
    const OVERHEAD_SIZE: usize;
    const NB_FRAMES: usize;
    fn encrypt(&mut self, input: PipelinePayload<Opts>) -> Option<AddressedTimedPayload>;
}

/// Full client-side outbound message pipeline.
///
/// Composes all seven processing stages ([`Chunking`], [`Reliability`], [`PayloadFraming`],
/// [`Obfuscation`], [`RoutingSecurity`], and the shared [`WireWrappingPipeline`], which is
/// framing and transport) into a single `process` call that takes a raw byte
/// payload and returns a list of timestamped transport packets ready for sending.
///
/// Every stage runs unconditionally; a pipeline that does not want a given stage
/// composes a no-op implementation for it (see the `NoOp*` marker traits), whose
/// overhead is `0`.
///
/// # Type Parameters
/// - `Pkt`: Final transport packet type produced by transport.
/// - `Opts`: Opaque per-message metadata threaded through the pipeline up to payload framing,
///   which hands on its own `FramedOpts` instead. Routing security uses those up, so the wire
///   stages are the ones for `()` options.
///
/// # Provided Methods
/// - `framed_payload_size`: The size of a payload once framed, which routing security builds
///   every packet around: `frame_payload_size` (via [`WireWrappingPipeline`]) times `NB_FRAMES`,
///   minus the routing-security overhead.
/// - `payload_content_size`: The room for what payload framing is handed: `framed_payload_size`
///   minus the payload-framing overhead.
/// - `chunk_size`: `payload_content_size` minus the reliability overhead.
/// - `process`: Runs the full pipeline in order:
///   chunk → reliability encode → frame payload → obfuscate → encrypt → frame → transport.
///
/// The sizes take no pipeline, so they can be asked of the type before one is built.
pub trait ClientWrappingPipeline<Pkt, Opts>:
    Chunking<Opts>
    + Reliability<Opts>
    + PayloadFraming<Opts>
    + Obfuscation<<Self as PayloadFraming<Opts>>::FramedOpts>
    + RoutingSecurity<<Self as PayloadFraming<Opts>>::FramedOpts>
    + WireWrappingPipeline<Pkt, ()>
{
    fn framed_payload_size() -> usize {
        // Frame size comes from WireWrappingPipeline
        // SAFETY : While this CAN technically fail, it means that something is wrong in the code and it's pointless to continue anyway
        #[expect(clippy::expect_used)]
        (Self::frame_payload_size() * <Self as RoutingSecurity<_>>::NB_FRAMES)
            .checked_sub(<Self as RoutingSecurity<_>>::OVERHEAD_SIZE)
            .expect("not enough room in a packet for routing security overhead")
    }

    fn payload_content_size() -> usize {
        // SAFETY : While this CAN technically fail, it means that something is wrong in the code and it's pointless to continue anyway
        #[expect(clippy::expect_used)]
        Self::framed_payload_size()
            .checked_sub(<Self as PayloadFraming<Opts>>::OVERHEAD_SIZE)
            .expect("not enough room in a packet for payload framing overhead")
    }

    fn chunk_size() -> usize {
        // SAFETY : While this CAN technically fail, it means that something is wrong in the code and it's pointless to continue anyway
        #[expect(clippy::expect_used)]
        Self::payload_content_size()
            .checked_sub(<Self as Reliability<Opts>>::OVERHEAD_SIZE)
            .expect("not enough room in a packet for reliability overhead")
    }

    fn process(
        &mut self,
        input: Option<PipelineInput<Opts>>, // Optional to be able to tick the pipeline without input
        timestamp: Instant,
    ) -> Result<Vec<AddressedTimedData<Pkt>>, <Self as Transport<Pkt>>::Error> {
        let mut chunks = if let Some(input) = input {
            let chunk_size = Self::chunk_size();
            self.chunked(input.into_payload(timestamp), chunk_size, timestamp)
        } else {
            Vec::new()
        };

        // Reliability stage
        chunks = if chunks.is_empty() {
            // Even if we had nothing go into the reliability stage, we need to catch potential retransmissions
            self.reliable_encode(None, timestamp)
        } else {
            chunks
                .into_iter()
                .flat_map(|chunk| self.reliable_encode(Some(chunk), timestamp))
                .collect()
        };

        // Payload-framing stage
        let mut framed = if chunks.is_empty() {
            // Even if we had nothing go into the payload-framing stage, we need to catch payloads it held earlier
            self.frame_payload(None, timestamp)
        } else {
            chunks
                .into_iter()
                .flat_map(|chunk| self.frame_payload(Some(chunk), timestamp))
                .collect()
        };

        // Obfuscation stage
        framed = if framed.is_empty() {
            // Even if we had nothing go into the obfuscation stage, we need to catch potential cover traffic
            self.obfuscate(None, timestamp)
        } else {
            framed
                .into_iter()
                .flat_map(|payload| self.obfuscate(Some(payload), timestamp))
                .collect()
        };

        // Routing-security stage, then the wire layer; a payload that cannot be encrypted comes to nothing
        let mut packets = Vec::new();
        for payload in framed {
            if let Some(encrypted) = self.encrypt(payload) {
                packets.extend(self.wire_wrap(encrypted)?);
            }
        }

        Ok(packets)
    }
}

/// Dyn-compatible mirror of [`ClientWrappingPipeline`].
///
/// All associated constants from the sub-traits are exposed as methods so the
/// trait can be used as `dyn DynClientWrappingPipeline<Pkt, Opts>`, erasing the
/// concrete pipeline type while keeping `Pkt` and `Opts` visible.
///
/// Implement [`ClientWrappingPipeline`] on your concrete type; the blanket impl
/// below provides `DynClientWrappingPipeline` for free.
pub trait DynClientWrappingPipeline<Pkt, Opts> {
    /// On-wire size of an output packet in bytes.
    fn packet_size(&self) -> usize;

    /// Run the full client wrapping pipeline; see [`ClientWrappingPipeline::process`].
    ///
    /// The transport error is boxed because this trait erases the concrete pipeline, and with it
    /// the associated error type.
    fn process(
        &mut self,
        input: Option<PipelineInput<Opts>>,
        timestamp: Instant,
    ) -> Result<Vec<AddressedTimedData<Pkt>>, Box<dyn std::error::Error + Send + Sync>>;
}

impl<T, Pkt, Opts> DynClientWrappingPipeline<Pkt, Opts> for T
where
    T: ClientWrappingPipeline<Pkt, Opts>,
    <T as Transport<Pkt>>::Error: std::error::Error + Send + Sync + 'static,
{
    fn packet_size(&self) -> usize {
        <T as WireWrappingPipeline<Pkt, ()>>::PACKET_SIZE
    }

    fn process(
        &mut self,
        input: Option<PipelineInput<Opts>>,
        timestamp: Instant,
    ) -> Result<Vec<AddressedTimedData<Pkt>>, Box<dyn std::error::Error + Send + Sync>> {
        ClientWrappingPipeline::process(self, input, timestamp).map_err(Into::into)
    }
}

/// Full client-side inbound pipeline.
///
/// Combines the shared [`WireUnwrappingPipeline`] (transport + framing unwrap) with a
/// blank [`process_unwrapped`](Self::process_unwrapped) step that the implementor
/// fills in (routing-security decrypt, reliability decode, chunk reassembly, etc.).
///
/// # Type Parameters
/// - `Pkt`: Transport packet type consumed as input.
/// - `Mk`: Message-kind marker returned alongside reassembled payloads.
///
/// # Associated Types
/// - `Output`: What a complete message decodes to.
///
/// # Required Methods
/// - `process_unwrapped`: Called with the reassembled payload and its message kind
///   once a complete message is available. Returns the decoded message,
///   or `None` when there is nothing to hand on: reassembly is still in
///   progress, or the message was one the pipeline handles itself.
///
/// # Provided Methods
/// - `unwrap`: Strips the wire layers via [`WireUnwrappingPipeline::wire_unwrap`],
///   then delegates to `process_unwrapped`.
pub trait ClientUnwrappingPipeline<Pkt, Mk>: WireUnwrappingPipeline<Pkt, Mk> {
    type Output;

    fn process_unwrapped(&mut self, payload: TimedPayload, kind: Mk) -> Option<Self::Output>;

    fn unwrap(
        &mut self,
        input: Pkt,
        timestamp: Instant,
    ) -> Result<Option<Self::Output>, Self::Error> {
        Ok(self
            .wire_unwrap(input, timestamp)?
            .and_then(|(payload, kind)| self.process_unwrapped(payload, kind)))
    }
}
