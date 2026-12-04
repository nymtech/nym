// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use anyhow::Context;
use clap::Parser;
use nym_crypto::asymmetric::ed25519;
use std::path::PathBuf;
use std::time::Duration;
use zeroize::Zeroizing;

#[derive(Debug, Parser)]
pub struct Args {
    /// Path to the audit key's private key (example: audit_key.pem)
    #[clap(long, group = "audit_key")]
    pub private_key_file: Option<PathBuf>,

    /// The audit key's private key, base58 encoded (or the NYM_AUDIT_PRIVATE_KEY environment variable)
    #[clap(long, group = "audit_key")]
    pub private_key: Option<String>,

    /// Identity key of the orchestrator the token is for, as announced on chain
    #[clap(long)]
    pub orchestrator_identity_key: ed25519::PublicKey,

    /// How long the token stays valid (example: 10m)
    #[clap(long, value_parser = humantime::parse_duration, default_value = "10m")]
    pub lifetime: Duration,
}

pub fn issue_audit_token(args: Args) -> anyhow::Result<()> {
    let audit_key: ed25519::PrivateKey = if let Some(path) = args.private_key_file {
        nym_pemstore::load_key(path).context("failed to load the audit key")?
    } else {
        // not clap's `env`: an env-supplied value would conflict with --private-key-file
        let private_key = args
            .private_key
            .or_else(|| std::env::var("NYM_AUDIT_PRIVATE_KEY").ok())
            .map(Zeroizing::new)
            .context(
                "no audit key: set --private-key-file, --private-key or NYM_AUDIT_PRIVATE_KEY",
            )?;
        ed25519::PrivateKey::from_base58_string(private_key.as_str())
            .context("malformed audit key provided")?
    };

    println!(
        "{}",
        nym_jwt::issue_token(&audit_key, &args.orchestrator_identity_key, args.lifetime)
    );
    Ok(())
}
