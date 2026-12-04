// Copyright 2026 Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

pub mod api;
pub mod models;

#[cfg(feature = "client")]
pub mod client;

/// The version of the requests, assignments and results the agent and the orchestrator exchange,
/// which must be equal on both sides. Raise it whenever one of them changes in a way a build of the
/// other side from before the change cannot read.
pub const PROTOCOL_VERSION: u32 = 1;

/// Generates a function that returns the full absolute path for a route
/// by concatenating a parent prefix with a suffix.
macro_rules! absolute_route {
    ( $name:ident, $parent:expr, $suffix:expr ) => {
        pub fn $name() -> String {
            format!("{}{}", $parent, $suffix)
        }
    };
}

/// Route constants and absolute-path helpers for the orchestrator HTTP API.
/// Used by both the orchestrator server (for route registration) and the agent
/// client (for constructing request URLs).
pub mod routes {
    pub const ROOT: &str = "/";
    pub const V1: &str = "/v1";
    pub const SWAGGER: &str = "/swagger";

    pub mod v1 {
        pub const BUILD_INFORMATION: &str = "/build-information";
        pub const HEALTH: &str = "/health";
        pub const SUMMARY: &str = "/summary";
        pub const AGENT: &str = "/agent";
        pub const METRICS: &str = "/metrics";
        pub const RESULTS: &str = "/results";
        pub const AGGREGATES: &str = "/aggregates";

        absolute_route!(build_information_absolute, super::V1, BUILD_INFORMATION);
        absolute_route!(health_absolute, super::V1, HEALTH);
        absolute_route!(summary_absolute, super::V1, SUMMARY);
        absolute_route!(agent_absolute, super::V1, AGENT);
        absolute_route!(metrics_absolute, super::V1, METRICS);
        absolute_route!(results_absolute, super::V1, RESULTS);
        absolute_route!(aggregates_absolute, super::V1, AGGREGATES);

        pub mod agent {
            use super::*;

            pub const ANNOUNCE: &str = "/announce";
            pub const REQUEST_WORK_ASSIGNMENT: &str = "/request-work-assignment";
            pub const SUBMIT_WORK_RESULT: &str = "/submit-work-result";

            absolute_route!(announce_absolute, agent_absolute(), ANNOUNCE);
            absolute_route!(
                request_work_assignment_absolute,
                agent_absolute(),
                REQUEST_WORK_ASSIGNMENT
            );
            absolute_route!(
                submit_work_result_absolute,
                agent_absolute(),
                SUBMIT_WORK_RESULT
            );
        }

        pub mod metrics {
            use super::*;

            pub const PROMETHEUS: &str = "/prometheus";

            absolute_route!(prometheus_absolute, metrics_absolute(), PROMETHEUS);
        }

        pub mod results {
            use super::*;

            // a completed run is addressed by its kind, since a testrun id is unique only within one
            pub const TESTRUN_BY_ID: &str = "/testrun/{kind}/{id}";
            pub const NYM_NODE_BY_NODE_ID: &str = "/nym-node/{node_id}";
            pub const NYM_NODE_TESTRUNS: &str = "/nym-node/{node_id}/testruns/{kind}";
            pub const TESTRUNS_IN_PROGRESS: &str = "/testruns-in-progress";
            pub const TESTRUNS: &str = "/testruns/{kind}";
            pub const NYM_NODES: &str = "/nym-nodes";
            pub const FIVE_HOP_MIXNET_SESSIONS_EPOCH: &str =
                "/five-hop-mixnet-sessions/epoch/{mixnet_epoch}";

            absolute_route!(testrun_by_id_absolute, results_absolute(), TESTRUN_BY_ID);
            absolute_route!(
                nym_node_by_node_id_absolute,
                results_absolute(),
                NYM_NODE_BY_NODE_ID
            );
            absolute_route!(
                nym_node_testruns_absolute,
                results_absolute(),
                NYM_NODE_TESTRUNS
            );
            absolute_route!(
                testruns_in_progress_absolute,
                results_absolute(),
                TESTRUNS_IN_PROGRESS
            );
            absolute_route!(testruns_absolute, results_absolute(), TESTRUNS);
            absolute_route!(nym_nodes_absolute, results_absolute(), NYM_NODES);
            absolute_route!(
                five_hop_mixnet_sessions_epoch_absolute,
                results_absolute(),
                FIVE_HOP_MIXNET_SESSIONS_EPOCH
            );
        }

        pub mod aggregates {
            use super::*;

            pub const EPOCH: &str = "/epoch/{mixnet_epoch}";
            pub const NYM_NODE_EPOCH: &str = "/nym-node/{node_id}/epoch/{mixnet_epoch}";

            absolute_route!(epoch_absolute, aggregates_absolute(), EPOCH);
            absolute_route!(
                nym_node_epoch_absolute,
                aggregates_absolute(),
                NYM_NODE_EPOCH
            );
        }
    }
}
