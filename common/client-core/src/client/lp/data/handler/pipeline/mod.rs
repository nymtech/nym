// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! The client's two ends of the LP data plane: bytes in, bytes out.
//!
//! Both are built from the trait stacks in [`nym_lp_data`], so both are plain synchronous state
//! machines. Inbound runs on blocking workers, outbound on the handler's tick. Neither knows about
//! channels or scheduling - that is the handler's, and it is what keeps these testable on their
//! own; the timestamp a call is handed is all they see of a tick. The stages a provider's pipelines
//! share with them are in [`stages`](crate::client::lp::stages).
//!
//! ```text
//! outbound   bytes -> chunk -> reliability -> payload framing -> obfuscation -> routing security -> frame -> transport
//! inbound            transport -> unframe  -> routing security -> payload frame -> reassembly -> bytes
//! ```

pub mod inbound;
pub mod outbound;

#[cfg(test)]
mod tests;

pub(crate) use inbound::LpInboundPipeline;
pub(crate) use outbound::LpOutboundPipeline;
