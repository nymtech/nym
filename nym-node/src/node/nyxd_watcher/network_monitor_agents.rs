// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Real-time blockchain watcher for Network Monitor agents changes.
//!
//! This module processes blockchain transactions involving the Network Monitors smart contract
//! and automatically updates the list of authorised network monitor agents whenever it is invoked.
//!
//! # Authorisation Flow
//!
//! 1. Network Monitor orchestrator submits `AuthoriseNetworkMonitor { address }` to the contract
//! 2. Transaction is committed to Nyx blockchain
//! 3. This module receives the message via `MsgModule::handle_msg()`
//! 4. The agent is folded into the node's [`AuthorisedAgentsView`]
//! 5. Future packets from that IP can bypass replay protection until revoked
//!
//! # Security
//!
//! Only transactions executed against the configured Network Monitors contract address are
//! processed.

use crate::node::authorised_agents::{AuthorisedAgent, AuthorisedAgentsView};
use async_trait::async_trait;
use nym_validator_client::nyxd::cosmwasm::MsgExecuteContract;
use nym_validator_client::nyxd::nym_network_monitors_contract_common::ExecuteMsg;
use nym_validator_client::nyxd::{AccountId, Any, Msg, Name};
use nyxd_scraper_shared::error::ScraperError;
use nyxd_scraper_shared::{DecodedMessage, MsgModule, ParsedTransactionDetails, parse_msg};
use tracing::error;

/// Blockchain message handler for Network Monitor agent authorisation events.
///
/// Watches for `MsgExecuteContract` messages targeting the Network Monitors smart contract
/// and updates the runtime view of authorised agents accordingly.
pub(crate) struct NetworkMonitorAgentsModule {
    /// The on-chain address of the Network Monitors smart contract.
    /// Only messages to this contract are processed.
    pub(crate) contract_address: AccountId,

    /// Shared handle to every structure derived from the authorised-agent set.
    /// Updates are immediately visible to all packet processing threads.
    pub(crate) authorised_agents: AuthorisedAgentsView,
}

impl NetworkMonitorAgentsModule {
    pub(crate) fn new(
        contract_address: AccountId,
        authorised_agents: AuthorisedAgentsView,
    ) -> Self {
        Self {
            contract_address,
            authorised_agents,
        }
    }
}

#[async_trait]
impl MsgModule for NetworkMonitorAgentsModule {
    // we're only interested in contract messages
    fn type_url(&self) -> String {
        <MsgExecuteContract as Msg>::Proto::type_url()
    }

    async fn handle_msg(
        &mut self,
        _: usize,
        msg: &Any,
        _: &DecodedMessage,
        tx: &ParsedTransactionDetails,
    ) -> Result<(), ScraperError> {
        // don't process failed transactions
        if !tx.tx_result.code.is_ok() {
            return Ok(());
        }

        // propagate error as this is a critical failure indicating our code is incompatible with
        // the current CometBFT schema so parsing can't proceed
        let execute_msg: MsgExecuteContract = parse_msg(msg)?;

        // not the contract we're interested in
        if execute_msg.contract != self.contract_address {
            return Ok(());
        }

        let exec_msg: ExecuteMsg = match serde_json::from_slice(&execute_msg.msg) {
            Ok(msg) => msg,
            Err(err) => {
                // do NOT propagate error. this just means the contract might have updated.
                // further block processing should continue
                error!(
                    "failed to parse out network monitors contract ExecuteMsg - has the contact schema been updated? error was: {err}"
                );
                return Ok(());
            }
        };

        match exec_msg {
            ExecuteMsg::AuthoriseNetworkMonitor {
                mixnet_address,
                bs58_x25519_noise,
                noise_version,
                bs58_ed25519_identity,
            } => {
                // the contract refuses an authorisation from anyone but the address's holder, so
                // the sender of a successful one is the entry's `authorised_by`
                if let Some(agent) = AuthorisedAgent::parse_announced(
                    mixnet_address,
                    execute_msg.sender,
                    &bs58_x25519_noise,
                    noise_version,
                    bs58_ed25519_identity.as_deref(),
                ) {
                    self.authorised_agents.add_agent(agent).await
                }
            }
            ExecuteMsg::RevokeNetworkMonitor { address } => {
                self.authorised_agents.remove_agent(address).await
            }
            ExecuteMsg::RevokeAllNetworkMonitors => self.authorised_agents.remove_all().await,
            // the contract removes a revoked orchestrator's agents with it
            ExecuteMsg::RevokeNetworkMonitorOrchestrator { address } => {
                match address.parse::<AccountId>() {
                    Ok(orchestrator) => {
                        self.authorised_agents
                            .remove_agents_authorised_by(&orchestrator)
                            .await
                    }
                    Err(err) => error!(
                        "the revoked network monitor orchestrator {address} is not a valid account ({err}) - its agents are kept"
                    ),
                }
            }

            // we're not interested in those messages
            ExecuteMsg::UpdateAdmin { .. }
            | ExecuteMsg::AuthoriseNetworkMonitorOrchestrator { .. }
            | ExecuteMsg::UpdateOrchestratorIdentityKey { .. }
            | ExecuteMsg::UpdateOrchestratorApiUrl { .. }
            | ExecuteMsg::AddAuditKey { .. }
            | ExecuteMsg::RemoveAuditKey { .. } => {}
        }

        Ok(())
    }
}
