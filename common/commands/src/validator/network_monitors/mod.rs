// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use clap::{Args, Subcommand};

pub mod issue_audit_token;

#[derive(Debug, Args)]
#[clap(args_conflicts_with_subcommands = true, subcommand_required = true)]
pub struct NetworkMonitors {
    #[clap(subcommand)]
    pub command: Option<NetworkMonitorsCommands>,
}

#[derive(Debug, Subcommand)]
pub enum NetworkMonitorsCommands {
    /// Issue an audit token for one orchestrator
    IssueAuditToken(crate::validator::network_monitors::issue_audit_token::Args),
}
