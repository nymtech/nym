// Copyright 2025 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use crate::config::RegistrationClientConfig;
use crate::config::RegistrationMode;
use crate::error::RegistrationClientError;
use crate::types::RegistrationResult;
use nym_ip_packet_client::IprClientConnect;
use nym_registration_common::AssignedAddresses;
use nym_sdk::mixnet::{EventReceiver, MixnetClient, Recipient};
use tokio_util::sync::CancellationToken;

pub struct MixnetBasedRegistrationClient {
    pub(crate) mixnet_client: MixnetClient,
    pub(crate) config: RegistrationClientConfig,
    pub(crate) mixnet_client_address: Recipient,
    pub(crate) cancel_token: CancellationToken,
    pub(crate) event_rx: EventReceiver,
}

// Bundle of an actual error and the underlying mixnet client so it can be shutdown correctly if needed
struct RegistrationError {
    mixnet_client: Box<MixnetClient>,
    source: crate::RegistrationClientError,
}

impl MixnetBasedRegistrationClient {
    async fn register_mix_exit(self) -> Result<RegistrationResult, RegistrationError> {
        let entry_mixnet_gateway_ip = self.config.entry.node.ip_address;

        let exit_mixnet_gateway_ip = self.config.exit.node.ip_address;

        let Some(ipr_address) = self.config.exit.node.ipr_address else {
            return Err(RegistrationError {
                mixnet_client: Box::new(self.mixnet_client),
                source: RegistrationClientError::NoIpPacketRouterAddress {
                    node_id: self.config.exit.node.identity.to_base58_string(),
                },
            });
        };

        let mut ipr_client =
            IprClientConnect::new(self.mixnet_client, self.cancel_token.child_token());

        let interface_addresses = match self
            .cancel_token
            .run_until_cancelled(ipr_client.connect(ipr_address))
            .await
        {
            Some(Ok(addr)) => addr,
            Some(Err(e)) => {
                return Err(RegistrationError {
                    mixnet_client: Box::new(ipr_client.into_mixnet_client()),
                    source: RegistrationClientError::ConnectToIpPacketRouter(e),
                });
            }
            None => {
                return Err(RegistrationError {
                    mixnet_client: Box::new(ipr_client.into_mixnet_client()),
                    source: RegistrationClientError::Cancelled,
                });
            }
        };

        Ok(RegistrationResult::mixnet(
            ipr_client.into_mixnet_client(),
            AssignedAddresses {
                interface_addresses,
                exit_mix_address: ipr_address,
                mixnet_client_address: self.mixnet_client_address,
                entry_mixnet_gateway_ip,
                exit_mixnet_gateway_ip,
            },
            self.event_rx,
        ))
    }

    pub(crate) async fn register(self) -> Result<RegistrationResult, RegistrationClientError> {
        let registration_result = match self.config.mode {
            RegistrationMode::Mixnet => self.register_mix_exit().await,
            // wireguard registers over LP, so the builder never hands it to this client
            RegistrationMode::Wireguard => Err(RegistrationError {
                mixnet_client: Box::new(self.mixnet_client),
                source: RegistrationClientError::UnsupportedMode,
            }),
        };

        // If we failed to register, shut down the mixnet client and wait for it to exit
        match registration_result {
            Ok(result) => Ok(result),
            Err(error) => {
                tracing::debug!("Registration failed");
                tracing::debug!("Shutting down mixnet client");
                error.mixnet_client.disconnect().await;
                tracing::debug!("Mixnet client stopped");
                Err(error.source)
            }
        }
    }
}
