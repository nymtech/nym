// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use std::time::Instant;

use crate::clients::traits::{
    Chunking, ClientWrappingPipeline, Obfuscation, PayloadFraming, Reliability, RoutingSecurity,
};
use crate::common::traits::{Framing, Transport, WireWrappingPipeline};
use crate::{AddressedTimedData, AddressedTimedPayload, PipelinePayload};

/// Generic composition struct that implements [`ClientWrappingPipeline`] by
/// delegating each stage to a held component.
///
/// `PACKET_SIZE` is the on-wire size of an output packet in bytes, its
/// [`WireWrappingPipeline::PACKET_SIZE`]. The other type parameters correspond to the seven
/// pipeline stages:
/// - `C`: [`Chunking`]
/// - `R`: [`Reliability`]
/// - `Pf`: [`PayloadFraming`]
/// - `O`: [`Obfuscation`]
/// - `Rs`: [`RoutingSecurity`]
/// - `F`: [`Framing`]
/// - `T`: [`Transport`]
pub struct Pipeline<const PACKET_SIZE: usize, C, R, Pf, O, Rs, F, T> {
    pub chunking: C,
    pub reliability: R,
    pub payload_framing: Pf,
    pub obfuscation: O,
    pub security: Rs,
    pub framing: F,
    pub transport: T,
}

impl<const PACKET_SIZE: usize, Opts, C, R, Pf, O, Rs, F, T> Chunking<Opts>
    for Pipeline<PACKET_SIZE, C, R, Pf, O, Rs, F, T>
where
    C: Chunking<Opts>,
{
    fn chunked(
        &mut self,
        input: PipelinePayload<Opts>,
        chunk_size: usize,
        timestamp: Instant,
    ) -> Vec<PipelinePayload<Opts>> {
        self.chunking.chunked(input, chunk_size, timestamp)
    }
}

impl<const PACKET_SIZE: usize, Opts, C, R, Pf, O, Rs, F, T> Reliability<Opts>
    for Pipeline<PACKET_SIZE, C, R, Pf, O, Rs, F, T>
where
    R: Reliability<Opts>,
{
    const OVERHEAD_SIZE: usize = R::OVERHEAD_SIZE;

    fn reliable_encode(
        &mut self,
        input: Option<PipelinePayload<Opts>>,
        timestamp: Instant,
    ) -> Vec<PipelinePayload<Opts>> {
        self.reliability.reliable_encode(input, timestamp)
    }
}

impl<const PACKET_SIZE: usize, Opts, C, R, Pf, O, Rs, F, T> PayloadFraming<Opts>
    for Pipeline<PACKET_SIZE, C, R, Pf, O, Rs, F, T>
where
    Pf: PayloadFraming<Opts>,
{
    type FramedOpts = Pf::FramedOpts;
    const OVERHEAD_SIZE: usize = Pf::OVERHEAD_SIZE;

    fn frame_payload(
        &mut self,
        input: Option<PipelinePayload<Opts>>,
        timestamp: Instant,
    ) -> Vec<PipelinePayload<Pf::FramedOpts>> {
        self.payload_framing.frame_payload(input, timestamp)
    }
}

impl<const PACKET_SIZE: usize, Opts, C, R, Pf, O, Rs, F, T> Obfuscation<Opts>
    for Pipeline<PACKET_SIZE, C, R, Pf, O, Rs, F, T>
where
    O: Obfuscation<Opts>,
{
    fn obfuscate(
        &mut self,
        input: Option<PipelinePayload<Opts>>,
        timestamp: Instant,
    ) -> Vec<PipelinePayload<Opts>> {
        self.obfuscation.obfuscate(input, timestamp)
    }
}

impl<const PACKET_SIZE: usize, Opts, C, R, Pf, O, Rs, F, T> RoutingSecurity<Opts>
    for Pipeline<PACKET_SIZE, C, R, Pf, O, Rs, F, T>
where
    Rs: RoutingSecurity<Opts>,
{
    const OVERHEAD_SIZE: usize = Rs::OVERHEAD_SIZE;
    const NB_FRAMES: usize = Rs::NB_FRAMES;

    fn encrypt(&mut self, input: PipelinePayload<Opts>) -> Option<AddressedTimedPayload> {
        self.security.encrypt(input)
    }
}

impl<const PACKET_SIZE: usize, Opts, C, R, Pf, O, Rs, F, T> Framing<Opts>
    for Pipeline<PACKET_SIZE, C, R, Pf, O, Rs, F, T>
where
    F: Framing<Opts>,
{
    type Frame = F::Frame;
    const OVERHEAD_SIZE: usize = F::OVERHEAD_SIZE;

    fn to_frame(
        &mut self,
        payload: PipelinePayload<Opts>,
        frame_size: usize,
    ) -> Vec<AddressedTimedData<F::Frame>> {
        self.framing.to_frame(payload, frame_size)
    }
}

impl<const PACKET_SIZE: usize, Pkt, C, R, Pf, O, Rs, F, T> Transport<Pkt>
    for Pipeline<PACKET_SIZE, C, R, Pf, O, Rs, F, T>
where
    T: Transport<Pkt>,
{
    type Frame = T::Frame;
    type Error = T::Error;
    const OVERHEAD_SIZE: usize = T::OVERHEAD_SIZE;

    fn to_transport_packet(
        &mut self,
        frame: AddressedTimedData<T::Frame>,
    ) -> Result<AddressedTimedData<Pkt>, Self::Error> {
        self.transport.to_transport_packet(frame)
    }
}

impl<const PACKET_SIZE: usize, Pkt, Opts, C, R, Pf, O, Rs, F, T> WireWrappingPipeline<Pkt, Opts>
    for Pipeline<PACKET_SIZE, C, R, Pf, O, Rs, F, T>
where
    F: Framing<Opts>,
    T: Transport<Pkt, Frame = F::Frame>,
{
    const PACKET_SIZE: usize = PACKET_SIZE;
}

impl<const PACKET_SIZE: usize, Pkt, Opts, C, R, Pf, O, Rs, F, T> ClientWrappingPipeline<Pkt, Opts>
    for Pipeline<PACKET_SIZE, C, R, Pf, O, Rs, F, T>
where
    C: Chunking<Opts>,
    R: Reliability<Opts>,
    Pf: PayloadFraming<Opts>,
    O: Obfuscation<Pf::FramedOpts>,
    Rs: RoutingSecurity<Pf::FramedOpts>,
    F: Framing<()>,
    T: Transport<Pkt, Frame = F::Frame>,
{
}
