// Copyright 2025 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

#[derive(thiserror::Error, Debug)]
pub enum RegistrationClientError {
    #[error("this registration client does not support the requested mode. This shouldn't happen")]
    UnsupportedMode,

    #[error("failed to build mixnet client")]
    BuildMixnetClient(#[source] Box<nym_sdk::Error>),

    #[error("failed to initialize storage")]
    StorageInitialization(#[source] Box<nym_sdk::Error>),

    #[error("failed to reset the client identity")]
    ResetClientIdentity(#[source] Box<nym_sdk::Error>),

    #[error("failed to connect to mixnet")]
    ConnectToMixnet(#[source] Box<nym_sdk::Error>),

    #[error("failed to connect to ip packet router")]
    ConnectToIpPacketRouter(#[source] nym_ip_packet_client::Error),

    #[error("the selected node does not have an IP packet router : {node_id}")]
    NoIpPacketRouterAddress { node_id: String },

    #[error("connection cancelled")]
    Cancelled,

    #[error("timeout connecting the mixnet client")]
    Timeout(#[from] tokio::time::error::Elapsed),

    #[error("LP registration not possible for gateway {node_id}: no LP address available")]
    LpRegistrationNotPossible { node_id: String },

    #[error("failed to register LP with entry gateway {gateway_id} at {lp_address}: {source}")]
    EntryGatewayRegisterLp {
        gateway_id: String,
        lp_address: std::net::SocketAddr,
        #[source]
        source: Box<crate::LpClientError>,
    },

    #[error("failed to register LP with exit gateway {gateway_id} at {lp_address}: {source}")]
    ExitGatewayRegisterLp {
        gateway_id: String,
        lp_address: std::net::SocketAddr,
        #[source]
        source: Box<crate::LpClientError>,
    },

    #[error("failed to generate keys due to insufficient randomness")]
    KeyGenerationFailure,

    #[error("failed to generate randomness: {0}")]
    RngFailure(#[from] getrandom::Error),
}
