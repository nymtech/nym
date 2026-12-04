// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use anyhow::bail;
use jwt_simple::claims::{Claims, NoCustomClaims};
use jwt_simple::common::VerificationOptions;
use jwt_simple::prelude::{EdDSAKeyPairLike, EdDSAPublicKeyLike};
use nym_crypto::asymmetric::ed25519;
use std::collections::HashSet;
use std::time::Duration;

/// Issue a token for `audience`, valid for `lifetime`.
pub fn issue_token(
    signing_key: &ed25519::PrivateKey,
    audience: &ed25519::PublicKey,
    lifetime: Duration,
) -> String {
    let claims = Claims::create(lifetime.into()).with_audience(audience.to_base58_string());

    // SAFETY: signing an EdDSA token over the standard claims is infallible
    #[allow(clippy::unwrap_used)]
    signing_key.to_jwt_compatible_keys().sign(claims).unwrap()
}

/// Verify a token against `verification_key` alone, never a key carried in the token.
pub fn verify_token(
    token: &str,
    verification_key: &ed25519::PublicKey,
    expected_audience: &ed25519::PublicKey,
) -> anyhow::Result<()> {
    let options = VerificationOptions {
        allowed_audiences: Some(HashSet::from([expected_audience.to_base58_string()])),
        time_tolerance: Some(Duration::ZERO.into()),
        accept_future: true,
        ..Default::default()
    };

    let claims = verification_key
        .to_jwt_compatible_key()
        .verify_token::<NoCustomClaims>(token, Some(options))?;
    if claims.expires_at.is_none() {
        bail!("the token carries no expiry");
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use jwt_simple::claims::JWTClaims;
    use jwt_simple::common::KeyMetadata;
    use jwt_simple::prelude::Clock;
    use nym_test_utils::helpers::dummy_ed25519_keypair;

    const LIFETIME: Duration = Duration::from_secs(60);

    fn sign(signing_key: &ed25519::PrivateKey, claims: JWTClaims<NoCustomClaims>) -> String {
        signing_key.to_jwt_compatible_keys().sign(claims).unwrap()
    }

    #[test]
    fn token_verifies_at_the_orchestrator_it_names() {
        let audit_key = dummy_ed25519_keypair(1);
        let orchestrator = dummy_ed25519_keypair(2);

        let token = issue_token(audit_key.private_key(), orchestrator.public_key(), LIFETIME);

        assert!(verify_token(&token, audit_key.public_key(), orchestrator.public_key()).is_ok());
    }

    #[test]
    fn token_for_another_orchestrator_is_refused() {
        let audit_key = dummy_ed25519_keypair(1);
        let orchestrator = dummy_ed25519_keypair(2);
        let other_orchestrator = dummy_ed25519_keypair(3);

        let token = issue_token(audit_key.private_key(), orchestrator.public_key(), LIFETIME);

        assert!(
            verify_token(
                &token,
                audit_key.public_key(),
                other_orchestrator.public_key()
            )
            .is_err()
        );
    }

    #[test]
    fn expired_token_is_refused() {
        let audit_key = dummy_ed25519_keypair(1);
        let orchestrator = dummy_ed25519_keypair(2);

        let mut claims = Claims::create(LIFETIME.into())
            .with_audience(orchestrator.public_key().to_base58_string());
        claims.expires_at = Some(Clock::now_since_epoch() - LIFETIME.into());
        let token = sign(audit_key.private_key(), claims);

        assert!(verify_token(&token, audit_key.public_key(), orchestrator.public_key()).is_err());
    }

    #[test]
    fn token_issued_by_a_clock_ahead_is_accepted() {
        let audit_key = dummy_ed25519_keypair(1);
        let orchestrator = dummy_ed25519_keypair(2);

        let mut claims = Claims::create(LIFETIME.into())
            .with_audience(orchestrator.public_key().to_base58_string());
        claims.issued_at = Some(Clock::now_since_epoch() + LIFETIME.into());
        claims.invalid_before = Some(Clock::now_since_epoch() + LIFETIME.into());
        claims.expires_at = Some(Clock::now_since_epoch() + LIFETIME.into() + LIFETIME.into());
        let token = sign(audit_key.private_key(), claims);

        assert!(verify_token(&token, audit_key.public_key(), orchestrator.public_key()).is_ok());
    }

    #[test]
    fn key_carried_in_the_token_is_ignored() {
        let audit_key = dummy_ed25519_keypair(1);
        let orchestrator = dummy_ed25519_keypair(2);
        let rogue_key = dummy_ed25519_keypair(3);

        let claims = Claims::create(LIFETIME.into())
            .with_audience(orchestrator.public_key().to_base58_string());
        let mut rogue_jwt_keys = rogue_key.private_key().to_jwt_compatible_keys();
        rogue_jwt_keys
            .attach_metadata(
                KeyMetadata::default().with_public_key(rogue_key.public_key().to_base58_string()),
            )
            .unwrap();
        let token = rogue_jwt_keys.sign(claims).unwrap();

        assert!(verify_token(&token, audit_key.public_key(), orchestrator.public_key()).is_err());
        assert!(verify_token(&token, rogue_key.public_key(), orchestrator.public_key()).is_ok());
    }

    #[test]
    fn token_without_audience_is_refused() {
        let audit_key = dummy_ed25519_keypair(1);
        let orchestrator = dummy_ed25519_keypair(2);

        let token = sign(audit_key.private_key(), Claims::create(LIFETIME.into()));

        assert!(verify_token(&token, audit_key.public_key(), orchestrator.public_key()).is_err());
    }

    #[test]
    fn token_without_expiry_is_refused() {
        let audit_key = dummy_ed25519_keypair(1);
        let orchestrator = dummy_ed25519_keypair(2);

        let mut claims = Claims::create(LIFETIME.into())
            .with_audience(orchestrator.public_key().to_base58_string());
        claims.expires_at = None;
        let token = sign(audit_key.private_key(), claims);

        assert!(verify_token(&token, audit_key.public_key(), orchestrator.public_key()).is_err());
    }
}
