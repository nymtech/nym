// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use nym_cli_commands::validator::network_monitors::issue_audit_token::issue_audit_token;
use nym_cli_commands::validator::network_monitors::{NetworkMonitors, NetworkMonitorsCommands};

pub(crate) fn execute(network_monitors: NetworkMonitors) -> anyhow::Result<()> {
    match network_monitors.command {
        Some(NetworkMonitorsCommands::IssueAuditToken(args)) => issue_audit_token(args),
        _ => unreachable!(),
    }
}
