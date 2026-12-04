// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use crate::constants::MAX_ORCHESTRATOR_API_URL_LENGTH;
use cosmwasm_std::Addr;
use cw_controllers::AdminError;
use std::net::SocketAddr;
use thiserror::Error;

#[derive(Error, Debug, PartialEq)]
pub enum NetworkMonitorsContractError {
    #[error("could not perform contract migration: {comment}")]
    FailedMigration { comment: String },

    #[error(transparent)]
    Admin(#[from] AdminError),

    #[error("unauthorised")]
    Unauthorized,

    #[error("address {addr} is not an authorised orchestrator")]
    NotAnOrchestrator { addr: Addr },

    #[error("Failed to recover x25519 public key from its base58 representation: {0}")]
    MalformedX25519AgentNoiseKey(String),

    #[error("Failed to recover ed25519 public key from its base58 representation: {0}")]
    MalformedEd25519OrchestratorIdentityKey(String),

    #[error("Failed to recover ed25519 public key from its base58 representation: {0}")]
    MalformedEd25519AgentIdentityKey(String),

    #[error("Failed to recover ed25519 public key from its base58 representation: {0}")]
    MalformedEd25519AuditKey(String),

    #[error("agent address {address} is held by another orchestrator ({holder})")]
    AgentAddressHeldByAnotherOrchestrator { address: SocketAddr, holder: Addr },

    #[error("agent address {address} is not in canonical form")]
    AgentAddressNotCanonical { address: SocketAddr },

    #[error(
        "the orchestrator API URL must be between 1 and {max} bytes long, got {length}",
        max = MAX_ORCHESTRATOR_API_URL_LENGTH
    )]
    InvalidOrchestratorApiUrlLength { length: usize },

    #[error(transparent)]
    StdErr(#[from] cosmwasm_std::StdError),
}
