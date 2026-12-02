// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use crate::storage::{retrieval_limits, AgentStorageKey, NETWORK_MONITORS_CONTRACT_STORAGE};
use cosmwasm_std::{Deps, StdResult};
use cw_controllers::AdminResponse;
use cw_storage_plus::Bound;
use nym_network_monitors_contract_common::{
    AuditKey, AuditKeysResponse, AuthorisedNetworkMonitorOrchestratorsResponse,
    AuthorisedNetworkMonitorsPagedResponse, NetworkMonitorsContractError,
};
use std::net::SocketAddr;

pub fn query_admin(deps: Deps) -> Result<AdminResponse, NetworkMonitorsContractError> {
    NETWORK_MONITORS_CONTRACT_STORAGE
        .contract_admin
        .query_admin(deps)
        .map_err(Into::into)
}

// no need for pagination as we don't expect even a double digit of those
pub fn query_network_monitor_orchestrators(
    deps: Deps,
) -> Result<AuthorisedNetworkMonitorOrchestratorsResponse, NetworkMonitorsContractError> {
    let authorised = NETWORK_MONITORS_CONTRACT_STORAGE
        .authorised_orchestrators
        .range(deps.storage, None, None, cosmwasm_std::Order::Ascending)
        .map(|record| record.map(|(_, details)| details))
        .collect::<StdResult<Vec<_>>>()?;

    Ok(AuthorisedNetworkMonitorOrchestratorsResponse { authorised })
}

pub fn query_network_monitor_agents(
    deps: Deps,
    start_after: Option<SocketAddr>,
    limit: Option<u32>,
) -> Result<AuthorisedNetworkMonitorsPagedResponse, NetworkMonitorsContractError> {
    let limit = limit
        .unwrap_or(retrieval_limits::AGENTS_DEFAULT_LIMIT)
        .min(retrieval_limits::AGENTS_MAX_LIMIT) as usize;

    let start = start_after.map(|addr| Bound::exclusive(AgentStorageKey::from(addr)));

    let authorised = NETWORK_MONITORS_CONTRACT_STORAGE
        .authorised_agents
        .range(deps.storage, start, None, cosmwasm_std::Order::Ascending)
        .take(limit)
        .map(|record| record.map(|(_, details)| details))
        .collect::<StdResult<Vec<_>>>()?;

    let start_next_after = authorised.last().map(|last| last.mixnet_address);

    Ok(AuthorisedNetworkMonitorsPagedResponse {
        authorised,
        start_next_after,
    })
}

// no need for pagination as the set is expected to stay small
pub fn query_audit_keys(deps: Deps) -> Result<AuditKeysResponse, NetworkMonitorsContractError> {
    let keys = NETWORK_MONITORS_CONTRACT_STORAGE
        .audit_keys
        .range(deps.storage, None, None, cosmwasm_std::Order::Ascending)
        .map(|record| record.map(|(key, metadata)| AuditKey { key, metadata }))
        .collect::<StdResult<Vec<_>>>()?;

    Ok(AuditKeysResponse { keys })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(test)]
    mod admin_query {
        use crate::queries::query_admin;
        use crate::testing::init_contract_tester;
        use nym_contracts_common_testing::{AdminExt, ChainOpts, ContractOpts, RandExt};
        use nym_network_monitors_contract_common::ExecuteMsg;

        #[test]
        fn returns_current_admin() -> anyhow::Result<()> {
            let mut test = init_contract_tester();

            let initial_admin = test.admin_unchecked();

            // initial
            let res = query_admin(test.deps())?;
            assert_eq!(res.admin, Some(initial_admin.to_string()));

            let new_admin = test.generate_account();

            // sanity check
            assert_ne!(initial_admin, new_admin);

            // after update
            test.execute_msg(
                initial_admin.clone(),
                &ExecuteMsg::UpdateAdmin {
                    admin: new_admin.to_string(),
                },
            )?;

            let updated_admin = query_admin(test.deps())?;
            assert_eq!(updated_admin.admin, Some(new_admin.to_string()));

            Ok(())
        }
    }

    #[cfg(test)]
    mod network_monitor_orchestrators_query {
        use super::*;
        use crate::testing::{init_contract_tester, NetworkMonitorsContractTesterExt};
        use nym_contracts_common_testing::{AdminExt, ContractOpts};
        use nym_network_monitors_contract_common::ExecuteMsg;

        #[test]
        fn returns_empty_list_when_there_are_no_extra_orchestrators() -> anyhow::Result<()> {
            // make sure to start with an empty state
            let mut test = init_contract_tester();
            test.remove_all_orchestrators();

            let res = query_network_monitor_orchestrators(test.deps())?;

            assert!(res.authorised.is_empty());

            Ok(())
        }

        #[test]
        fn returns_all_authorised_orchestrators() -> anyhow::Result<()> {
            // make sure to start with an empty state
            let mut test = init_contract_tester();
            test.remove_all_orchestrators();

            let orchestrator1 = test.add_orchestrator()?;
            let orchestrator2 = test.add_orchestrator()?;
            let orchestrator3 = test.add_orchestrator()?;

            let res = query_network_monitor_orchestrators(test.deps())?;

            assert_eq!(res.authorised.len(), 3);
            assert!(res.authorised.iter().any(|o| o.address == orchestrator1));
            assert!(res.authorised.iter().any(|o| o.address == orchestrator2));
            assert!(res.authorised.iter().any(|o| o.address == orchestrator3));

            Ok(())
        }

        #[test]
        fn does_not_return_revoked_orchestrators() -> anyhow::Result<()> {
            // make sure to start with an empty state
            let mut test = init_contract_tester();
            test.remove_all_orchestrators();

            let orchestrator1 = test.add_orchestrator()?;
            let orchestrator2 = test.add_orchestrator()?;

            test.execute_raw(
                test.admin_unchecked(),
                ExecuteMsg::RevokeNetworkMonitorOrchestrator {
                    address: orchestrator1.to_string(),
                },
            )?;

            let res = query_network_monitor_orchestrators(test.deps())?;

            assert!(!res.authorised.iter().any(|o| o.address == orchestrator1));
            assert!(res.authorised.iter().any(|o| o.address == orchestrator2));

            Ok(())
        }

        #[test]
        fn returns_entries_in_ascending_order() -> anyhow::Result<()> {
            // make sure to start with an empty state
            let mut test = init_contract_tester();
            test.remove_all_orchestrators();

            test.add_orchestrator()?;
            test.add_orchestrator()?;
            test.add_orchestrator()?;

            let res = query_network_monitor_orchestrators(test.deps())?;

            assert!(res
                .authorised
                .windows(2)
                .all(|window| window[0].address <= window[1].address));

            Ok(())
        }

        #[test]
        fn carries_an_announced_api_url() -> anyhow::Result<()> {
            let mut test = init_contract_tester();
            let announcing = test.add_orchestrator()?;
            let silent = test.add_orchestrator()?;
            let url = "https://monitor.example";

            test.execute_raw(
                announcing.clone(),
                ExecuteMsg::UpdateOrchestratorApiUrl {
                    url: url.to_string(),
                },
            )?;

            let res = query_network_monitor_orchestrators(test.deps())?;
            let announced = res
                .authorised
                .iter()
                .find(|o| o.address == announcing)
                .unwrap();
            let unannounced = res.authorised.iter().find(|o| o.address == silent).unwrap();

            assert_eq!(announced.api_url.as_deref(), Some(url));
            assert!(unannounced.api_url.is_none());

            Ok(())
        }
    }

    #[cfg(test)]
    mod audit_keys_query {
        use super::*;
        use crate::testing::init_contract_tester;
        use nym_contracts_common_testing::{AdminExt, ChainOpts, ContractOpts};
        use nym_network_monitors_contract_common::{AuditKey, AuditKeyMetadata, ExecuteMsg};

        #[test]
        fn returns_no_key_until_the_admin_adds_one() -> anyhow::Result<()> {
            let test = init_contract_tester();

            assert!(query_audit_keys(test.deps())?.keys.is_empty());

            Ok(())
        }

        #[test]
        fn returns_every_key_with_when_it_was_added_in_ascending_order() -> anyhow::Result<()> {
            let mut test = init_contract_tester();
            let admin = test.admin_unchecked();
            let key_a = bs58::encode([9u8; 32]).into_string();
            let key_b = bs58::encode([1u8; 32]).into_string();

            let a_added = test.env().block.time;
            test.execute_raw(
                admin.clone(),
                ExecuteMsg::AddAuditKey { key: key_a.clone() },
            )?;

            test.advance_day_of_blocks();
            let b_added = test.env().block.time;
            test.execute_raw(admin, ExecuteMsg::AddAuditKey { key: key_b.clone() })?;

            let mut expected = vec![
                AuditKey {
                    key: key_a,
                    metadata: AuditKeyMetadata::new(a_added),
                },
                AuditKey {
                    key: key_b,
                    metadata: AuditKeyMetadata::new(b_added),
                },
            ];
            expected.sort_by(|a, b| a.key.cmp(&b.key));

            assert_eq!(query_audit_keys(test.deps())?.keys, expected);

            Ok(())
        }
    }

    #[cfg(test)]
    mod network_monitor_agents_query {
        use super::*;
        use crate::testing::{
            init_contract_tester, storage_socket_comp, NetworkMonitorsContract,
            NetworkMonitorsContractTesterExt,
        };
        use nym_contracts_common_testing::{ContractOpts, ContractTester};
        use std::net::SocketAddr;

        fn storage_sorted_addresses(
            test: &mut ContractTester<NetworkMonitorsContract>,
            n: usize,
        ) -> Vec<SocketAddr> {
            let mut ips = Vec::new();
            for _ in 0..n {
                ips.push(test.random_socket());
            }

            ips.sort_by(|a, b| storage_socket_comp(*a, *b));
            ips
        }

        #[test]
        fn returns_empty_response_when_no_agents_are_authorised() -> anyhow::Result<()> {
            let test = init_contract_tester();

            let res = query_network_monitor_agents(test.deps(), None, None)?;

            assert!(res.authorised.is_empty());
            assert_eq!(res.start_next_after, None);

            Ok(())
        }

        #[test]
        fn returns_all_authorised_agents_below_default_limit() -> anyhow::Result<()> {
            let mut test = init_contract_tester();
            let agents = storage_sorted_addresses(&mut test, 5);

            for agent in &agents {
                test.add_dummy_agent(*agent)
            }

            let res = query_network_monitor_agents(test.deps(), None, None)?;

            assert_eq!(res.authorised.len(), agents.len());
            assert_eq!(res.start_next_after, agents.last().copied());

            for agent in &agents {
                assert!(res.authorised.iter().any(|a| a.mixnet_address == *agent));
            }

            Ok(())
        }

        #[test]
        fn respects_explicit_limit() -> anyhow::Result<()> {
            let mut test = init_contract_tester();
            let agents = storage_sorted_addresses(&mut test, 5);

            for agent in &agents {
                test.add_dummy_agent(*agent)
            }

            let res = query_network_monitor_agents(test.deps(), None, Some(2))?;

            assert_eq!(res.authorised.len(), 2);
            assert_eq!(res.authorised[0].mixnet_address, agents[0]);
            assert_eq!(res.authorised[1].mixnet_address, agents[1]);
            assert_eq!(res.start_next_after, Some(agents[1]));

            Ok(())
        }

        #[test]
        fn respects_start_after_for_pagination() -> anyhow::Result<()> {
            let mut test = init_contract_tester();
            let agents = storage_sorted_addresses(&mut test, 5);

            for agent in &agents {
                test.add_dummy_agent(*agent)
            }

            let res = query_network_monitor_agents(test.deps(), Some(agents[1]), Some(2))?;

            assert_eq!(res.authorised.len(), 2);
            assert_eq!(res.authorised[0].mixnet_address, agents[2]);
            assert_eq!(res.authorised[1].mixnet_address, agents[3]);
            assert_eq!(res.start_next_after, Some(agents[3]));

            Ok(())
        }

        #[test]
        fn caps_limit_at_maximum() -> anyhow::Result<()> {
            let mut test = init_contract_tester();
            let total = retrieval_limits::AGENTS_MAX_LIMIT as usize + 20;
            let agents = storage_sorted_addresses(&mut test, total);

            for agent in &agents {
                test.add_dummy_agent(*agent)
            }

            let res = query_network_monitor_agents(
                test.deps(),
                None,
                Some(retrieval_limits::AGENTS_MAX_LIMIT + 1),
            )?;

            assert_eq!(
                res.authorised.len(),
                retrieval_limits::AGENTS_MAX_LIMIT as usize
            );
            assert_eq!(
                res.start_next_after,
                Some(agents[retrieval_limits::AGENTS_MAX_LIMIT as usize - 1])
            );

            Ok(())
        }

        #[test]
        fn start_next_after_is_none_for_empty_page() -> anyhow::Result<()> {
            let mut test = init_contract_tester();
            let agents = storage_sorted_addresses(&mut test, 3);

            for agent in &agents {
                test.add_dummy_agent(*agent)
            }

            let res = query_network_monitor_agents(test.deps(), Some(agents[2]), Some(10))?;

            assert!(res.authorised.is_empty());
            assert_eq!(res.start_next_after, None);

            Ok(())
        }

        #[test]
        fn returns_entries_in_ascending_order() -> anyhow::Result<()> {
            let mut test = init_contract_tester();
            let agents = storage_sorted_addresses(&mut test, 6);

            for agent in &agents {
                test.add_dummy_agent(*agent)
            }

            let res = query_network_monitor_agents(test.deps(), None, None)?;

            assert!(res.authorised.windows(2).all(|window| storage_socket_comp(
                window[0].mixnet_address,
                window[1].mixnet_address
            )
            .is_le()));

            Ok(())
        }
    }
}
