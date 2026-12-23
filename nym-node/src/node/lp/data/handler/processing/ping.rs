// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! A registered client asking whether this node still holds its session.
//!
//! The answer is the ping itself, sent back unchanged as a pong: that it arrives at all is the
//! answer. Getting here already did the rest of the client's bidding - the ping authenticated on
//! its session, which refreshed both that session's TTL and where the client is reached.

use std::net::SocketAddr;

use nym_lp_data::packet::frame::PingContent;
use nym_lp_data::{PipelinePayload, TimedPayload};
use nym_sphinx_addressing::nodes::NymNodeRoutingAddress;

use crate::node::lp::data::handler::{error::LpDataHandlerError, messages::NymNodeMessage};
use crate::node::lp::data::shared::SharedLpDataState;

/// Turn a ping from `source` into the pong that answers it.
///
/// The pong goes to the client the ping names, which only says who it *claims* to be. It is sent
/// only if that client was last seen at `source`, so the pong always goes back to where the ping
/// came from: a false claim can at most get the sender a pong, encrypted on another client's
/// session, that it cannot read.
pub(crate) fn process(
    shared_state: &SharedLpDataState,
    ping: TimedPayload,
    version: u8,
    source: SocketAddr,
) -> Result<PipelinePayload<NymNodeMessage, NymNodeRoutingAddress>, LpDataHandlerError> {
    let claimed = PingContent::decode(version, &ping.data)?.sender;

    if shared_state.clients.last_seen(claimed) != Some(source) {
        return Err(LpDataHandlerError::UnboundPing {
            claimed,
            source_address: source,
        });
    }

    // content as it came, in the layout the client chose: it padded it, and has nothing to learn
    // from it
    Ok(PipelinePayload::new(
        ping.timestamp,
        ping.data,
        NymNodeMessage::Pong(version),
        NymNodeRoutingAddress::Client(claimed),
    ))
}
