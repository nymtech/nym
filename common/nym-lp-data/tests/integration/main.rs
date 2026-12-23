// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use std::time::Instant;

use nym_lp_data::clients::{traits::ClientWrappingPipeline, types::Pipeline};

use crate::common::{
    KekwObfuscation, MockChunking, MockLpFraming, MockLpTransport, MockReliability,
    MockSphinxSecurity, PassThroughPayloadFraming,
};

mod common;

#[test]
fn empty_input_yields_empty_output() {
    const PACKET_SIZE: usize = 64;

    let mut mock_pipeline = Pipeline::<PACKET_SIZE, _, _, _, _, _, _, _> {
        chunking: MockChunking,
        reliability: MockReliability,
        payload_framing: PassThroughPayloadFraming,
        security: MockSphinxSecurity,
        obfuscation: KekwObfuscation,
        framing: MockLpFraming,
        transport: MockLpTransport,
    };

    let output = mock_pipeline.process(None, Instant::now()).unwrap();

    assert!(output.is_empty());
}

// TODO More test to come later
