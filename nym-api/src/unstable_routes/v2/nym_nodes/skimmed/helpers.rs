// Copyright 2025 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use crate::support::http::state::AppState;
use crate::unstable_routes::helpers::{build_nym_nodes_response, refreshed_at};
use crate::unstable_routes::v2::nym_nodes::helpers::NodesParams;
use crate::unstable_routes::v2::nym_nodes::skimmed::PaginatedSkimmedNodes;
use axum::extract::{Query, State};
use nym_api_requests::models::described::v3::NymNodeDescriptionV3;
use nym_api_requests::models::OffsetDateTimeJsonSchemaWrapper;
use nym_api_requests::nym_nodes::{PaginatedCachedNodesResponseV2, SkimmedNodeV1};
use nym_http_api_common::Output;
use nym_mixnet_contract_common::Interval;
use std::time::Duration;

fn maybe_add_expires_header(
    output: Output,
    interval: Interval,
    current_key_rotation: u32,
    refreshed_at: OffsetDateTimeJsonSchemaWrapper,
    nodes: Vec<SkimmedNodeV1>,
) -> PaginatedSkimmedNodes {
    let base_response = output.to_response(
        PaginatedCachedNodesResponseV2::new_full(
            interval.current_epoch_absolute_id(),
            current_key_rotation,
            refreshed_at,
            nodes,
        )
        .fresh(interval),
    );

    // the response is valid until the epoch changes
    // (but add 2 minutes due to epoch transition not being instantaneous
    let epoch_end = interval.current_epoch_end();
    let expiration = epoch_end + Duration::from_secs(120);
    Ok(base_response.with_expires_header(expiration))
}

// hehe, what an abomination, but it's used in multiple different places and I hate copy-pasting code,
// especially if it has multiple loops, etc
pub(crate) async fn build_skimmed_nodes_response<'a, NI>(
    state: &'a AppState,
    Query(query_params): Query<NodesParams>,
    nym_nodes_subset: NI,
    active_only: bool,
    output: Output,
) -> PaginatedSkimmedNodes
where
    // iterator returning relevant subset of nym-nodes (like mixing nym-nodes, entries, etc.)
    NI: Iterator<Item = &'a NymNodeDescriptionV3> + 'a,
{
    // TODO: implement it
    let _ = query_params.per_page;
    let _ = query_params.page;

    // 1. get the rewarded set, after the interval so that a refresh in between cannot pin an older set
    let interval = state.nym_contract_cache().current_interval().await?;
    let rewarded_set = state.rewarded_set().await?;

    // 2. grab all annotations so that we could attach scores to the [nym] nodes
    let status_cache = state.node_status_cache().cache().await?;

    // 3. implicitly grab the relevant described nodes
    // (ideally it'd be tied directly to the NI iterator, but I couldn't defeat the compiler)
    let describe_cache = state.describe_nodes_cache_data().await?;

    let contract_cache = state.nym_contract_cache();

    let current_key_rotation = contract_cache.current_key_rotation_id().await?;

    // 4.0 If the client indicates that they already know about the current topology send empty response
    if let Some(client_known_epoch) = query_params.epoch_id {
        if client_known_epoch == interval.current_epoch_id() {
            return Ok(output
                .to_response(PaginatedCachedNodesResponseV2::no_updates(
                    interval.current_epoch_absolute_id(),
                    current_key_rotation,
                ))
                .with_expires_header(interval.current_epoch_end() + Duration::from_secs(120)));
        }
    }

    // 4. start building the response
    let nodes = build_nym_nodes_response(
        &rewarded_set,
        nym_nodes_subset,
        &status_cache.node_annotations,
        current_key_rotation,
        active_only,
    );

    // 5. if we allow legacy nodes, repeat the procedure for them, otherwise return just nym-nodes
    if let Some(true) = query_params.no_legacy {
        // min of all caches
        let refreshed_at = refreshed_at([
            rewarded_set.timestamp(),
            status_cache.timestamp(),
            describe_cache.timestamp(),
        ]);

        return maybe_add_expires_header(
            output,
            interval,
            current_key_rotation,
            refreshed_at,
            nodes,
        );
    }

    // min of all caches
    let refreshed_at = refreshed_at([
        rewarded_set.timestamp(),
        status_cache.timestamp(),
        describe_cache.timestamp(),
    ]);

    maybe_add_expires_header(output, interval, current_key_rotation, refreshed_at, nodes)
}

pub(crate) async fn nodes_basic(
    state: State<AppState>,
    Query(query_params): Query<NodesParams>,
    active_only: bool,
) -> PaginatedSkimmedNodes {
    let output = query_params.output.unwrap_or_default();

    // unfortunately we have to build the response semi-manually here as we need to add two sources of legacy nodes

    // 1. grab all relevant described nym-nodes
    let interval = state.nym_contract_cache().current_interval().await?;
    let rewarded_set = state.rewarded_set().await?;

    let describe_cache = state.describe_nodes_cache_data().await?;
    let all_nym_nodes = describe_cache.all_nym_nodes();
    let status_cache = state.node_status_cache().cache().await?;

    let current_key_rotation = state.nym_contract_cache().current_key_rotation_id().await?;

    let nodes = build_nym_nodes_response(
        &rewarded_set,
        all_nym_nodes,
        &status_cache.node_annotations,
        current_key_rotation,
        active_only,
    );

    // min of all caches
    let refreshed_at = refreshed_at([
        rewarded_set.timestamp(),
        status_cache.timestamp(),
        describe_cache.timestamp(),
    ]);

    Ok(output
        .to_response(PaginatedCachedNodesResponseV2::new_full(
            interval.current_epoch_absolute_id(),
            current_key_rotation,
            refreshed_at,
            nodes,
        ))
        .with_expires_header(interval.current_epoch_end() + Duration::from_secs(120)))
}

pub(crate) async fn mixnodes_basic(
    state: State<AppState>,
    query_params: Query<NodesParams>,
    active_only: bool,
) -> PaginatedSkimmedNodes {
    let output = query_params.output.unwrap_or_default();

    // 1. grab all relevant described nym-nodes
    let describe_cache = state.describe_nodes_cache_data().await?;
    let mixing_nym_nodes = describe_cache.mixing_nym_nodes();

    build_skimmed_nodes_response(
        &state.0,
        query_params,
        mixing_nym_nodes,
        active_only,
        output,
    )
    .await
}

pub(crate) async fn entry_gateways_basic(
    state: State<AppState>,
    query_params: Query<NodesParams>,
    active_only: bool,
) -> PaginatedSkimmedNodes {
    let output = query_params.output.unwrap_or_default();

    // 1. grab all relevant described nym-nodes
    let describe_cache = state.describe_nodes_cache_data().await?;
    let mixing_nym_nodes = describe_cache.entry_capable_nym_nodes();

    build_skimmed_nodes_response(
        &state.0,
        query_params,
        mixing_nym_nodes,
        active_only,
        output,
    )
    .await
}

pub(crate) async fn exit_gateways_basic(
    state: State<AppState>,
    query_params: Query<NodesParams>,
    active_only: bool,
) -> PaginatedSkimmedNodes {
    let output = query_params.output.unwrap_or_default();

    // 1. grab all relevant described nym-nodes
    let describe_cache = state.describe_nodes_cache_data().await?;
    let mixing_nym_nodes = describe_cache.exit_capable_nym_nodes();

    build_skimmed_nodes_response(
        &state.0,
        query_params,
        mixing_nym_nodes,
        active_only,
        output,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::response::IntoResponse;
    use cosmwasm_std::testing::mock_env;

    #[test]
    fn expires_header_is_set() {
        let interval = Interval::init_interval(24, Duration::from_secs(3600), &mock_env());

        let response = maybe_add_expires_header(
            Output::default(),
            interval,
            0,
            OffsetDateTimeJsonSchemaWrapper::default(),
            Vec::new(),
        )
        .ok()
        .unwrap()
        .into_response();

        // mock_env epoch starts 2019-10-23 02:23:39 UTC: end + 120 s
        assert_eq!(
            response.headers()["expires"],
            "Wed, 23 Oct 2019 03:25:39 GMT"
        );
    }
}
