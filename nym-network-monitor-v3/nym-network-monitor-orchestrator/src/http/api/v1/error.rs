// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

/// Unified error type for all v1 API endpoints.
/// The `Display` message from each variant is used as the HTTP response body.
#[derive(Debug, thiserror::Error)]
pub(crate) enum ApiError {
    #[error("agent information not found")]
    AgentNotFound,

    #[error(
        "the announced agent addresses are not a plain ipv4 / ipv6 pair - the ipv4 field must hold an ipv4 address and the ipv6 field an address that isn't an ipv4-mapped one"
    )]
    MalformedAgentAddresses,

    #[error("failed to announce agent to the network monitors contract")]
    ContractFailure,

    #[error("failed to read or write data from the database")]
    StorageFailure,

    #[error("some of the stored data is malformed and could not be parsed")]
    MalformedStoredData,

    #[error("agent hasn't been announced to the contract - can't assign testruns")]
    AgentNotAnnounced,

    #[error(
        "the agent speaks protocol version {agent} and this orchestrator speaks {orchestrator} - deploy the agent and the orchestrator from the same version"
    )]
    ProtocolVersionMismatch { agent: u32, orchestrator: u32 },

    #[error("no test run found with the requested id")]
    TestRunNotFound,

    #[error("no nym-node found with the requested node id")]
    NymNodeNotFound,

    #[error(
        "the submitted result does not carry the measurements expected for its test kind - the agent and this orchestrator disagree about the shape of a result"
    )]
    UnexpectedResultShape,

    #[error(
        "no test run is in progress for this node - its lease expired and the node was freed for reassignment before the result arrived"
    )]
    TestRunLeaseExpired,

    #[error(
        "the five-hop mixnet run is not in flight - it is unknown, already submitted or past its timeout, its epoch has already been scored, or five-hop liveness is off"
    )]
    FiveHopMixnetRunNotInFlight,

    #[error(
        "the five-hop mixnet run submission is invalid - a gateway is repeated, or a batch is unreadable or names another gateway"
    )]
    InvalidFiveHopMixnetRunSubmission,
}

impl ApiError {
    fn status_code(&self) -> StatusCode {
        use ApiError::*;

        match self {
            AgentNotFound
            | AgentNotAnnounced
            | MalformedAgentAddresses
            | UnexpectedResultShape
            | InvalidFiveHopMixnetRunSubmission => StatusCode::BAD_REQUEST,
            // the request was well-formed and would have been accepted earlier, so this is a
            // conflict with current state rather than a client error
            TestRunLeaseExpired | FiveHopMixnetRunNotInFlight => StatusCode::CONFLICT,
            TestRunNotFound | NymNodeNotFound => StatusCode::NOT_FOUND,
            ProtocolVersionMismatch { .. } => StatusCode::UPGRADE_REQUIRED,
            ContractFailure | StorageFailure | MalformedStoredData => {
                StatusCode::INTERNAL_SERVER_ERROR
            }
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status_code(), self.to_string()).into_response()
    }
}
