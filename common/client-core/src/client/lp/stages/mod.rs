// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! The pipeline stages a client and a service provider share, written once so that the two cannot
//! drift apart: chunking and reassembly, the payload framing stage with the options it converts
//! between, the routing security both build reply packets with, and what the last sphinx hop does
//! with a forward packet's frame.
//!
//! Each side composes them into pipelines of its own: the client's are in
//! [`data::handler::pipeline`](crate::client::lp::data::handler::pipeline), a provider's in its own
//! crate.

pub mod chunking;
pub mod forward_frame;
pub mod payload_framing;
pub mod routing_security;
