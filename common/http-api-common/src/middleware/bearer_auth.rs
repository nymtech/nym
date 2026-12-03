// Copyright 2024 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::IntoResponse;
use axum::{extract::Request, response::Response};
use futures::future::BoxFuture;
use std::sync::Arc;
use std::task::{Context, Poll};
use subtle::ConstantTimeEq;
use tower::{Layer, Service};
use tracing::{debug, instrument};
use zeroize::Zeroizing;

#[cfg(feature = "jwt")]
use nym_crypto::asymmetric::ed25519;
#[cfg(feature = "jwt")]
use std::sync::{PoisonError, RwLock};

#[derive(Debug, Clone)]
pub struct AuthLayer {
    accepted: Arc<[AcceptedToken]>,
}

impl AuthLayer {
    /// Accept a request whose bearer value matches `accepted`.
    pub fn new(accepted: impl Into<AcceptedToken>) -> Self {
        AuthLayer::builder(accepted).build()
    }

    /// Start a layer accepting `accepted`, to which more accepted tokens can be added.
    pub fn builder(accepted: impl Into<AcceptedToken>) -> AuthLayerBuilder {
        AuthLayerBuilder {
            accepted: vec![accepted.into()],
        }
    }
}

/// Collects the tokens an [`AuthLayer`] accepts, checked in the order added.
#[derive(Debug)]
pub struct AuthLayerBuilder {
    accepted: Vec<AcceptedToken>,
}

impl AuthLayerBuilder {
    /// Also accept `accepted`.
    #[must_use]
    pub fn or(mut self, accepted: impl Into<AcceptedToken>) -> Self {
        self.accepted.push(accepted.into());
        self
    }

    #[must_use]
    pub fn build(self) -> AuthLayer {
        AuthLayer {
            accepted: self.accepted.into(),
        }
    }
}

impl<S> Layer<S> for AuthLayer {
    type Service = RequireAuth<S>;

    fn layer(&self, inner: S) -> Self::Service {
        RequireAuth::new(inner, self.accepted.clone())
    }
}

/// A bearer value an [`AuthLayer`] accepts.
#[derive(Debug, Clone)]
pub enum AcceptedToken {
    /// This exact token, compared in constant time.
    Static(Arc<Zeroizing<String>>),

    /// A JWT for `audience` signed by any key `verification_keys` holds.
    #[cfg(feature = "jwt")]
    Jwt {
        verification_keys: VerificationKeys,
        audience: ed25519::PublicKey,
    },
}

impl AcceptedToken {
    fn accepts(&self, bearer_token: &str) -> bool {
        match self {
            AcceptedToken::Static(token) => {
                bool::from(token.as_bytes().ct_eq(bearer_token.as_bytes()))
            }
            #[cfg(feature = "jwt")]
            AcceptedToken::Jwt {
                verification_keys,
                audience,
            } => verification_keys.verifies(bearer_token, audience),
        }
    }
}

impl From<Arc<Zeroizing<String>>> for AcceptedToken {
    fn from(token: Arc<Zeroizing<String>>) -> Self {
        AcceptedToken::Static(token)
    }
}

/// Shared handle to the keys a JWT may be signed by.
#[cfg(feature = "jwt")]
#[derive(Debug, Clone)]
pub struct VerificationKeys {
    inner: Arc<RwLock<Vec<ed25519::PublicKey>>>,
}

#[cfg(feature = "jwt")]
impl VerificationKeys {
    pub fn new(keys: Vec<ed25519::PublicKey>) -> Self {
        VerificationKeys {
            inner: Arc::new(RwLock::new(keys)),
        }
    }

    /// Replace the held keys; meant for a single writer.
    pub fn store(&self, keys: Vec<ed25519::PublicKey>) {
        *self.inner.write().unwrap_or_else(PoisonError::into_inner) = keys;
    }

    /// Whether `token` verifies for `audience` against any held key.
    fn verifies(&self, token: &str, audience: &ed25519::PublicKey) -> bool {
        self.inner
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|key| nym_jwt::verify_token(token, key, audience).is_ok())
    }
}

#[derive(Debug, Clone)]
pub struct RequireAuth<S> {
    inner: S,
    accepted: Arc<[AcceptedToken]>,
}

impl<S> RequireAuth<S> {
    pub fn new(inner: S, accepted: Arc<[AcceptedToken]>) -> Self {
        RequireAuth { inner, accepted }
    }

    fn check_auth_header(&self, header: Option<&HeaderValue>) -> Result<(), &'static str> {
        let Some(token) = header else {
            return Err("`Authorization` header is missing");
        };

        let Ok(authorization) = token.to_str() else {
            return Err("`Authorization` header contains invalid characters");
        };

        let split = authorization.split_once(' ');
        let bearer_token = match split {
            // Found proper bearer
            Some(("Bearer", contents)) => contents,
            // Found empty bearer;
            _ if authorization == "Bearer" => "",
            // Found nothing
            _ => return Err("`Authorization` header must be a bearer token"),
        };

        if bearer_token.is_empty() {
            return Err("`Authorization` header must contain non-empty `Bearer` token");
        }

        if self
            .accepted
            .iter()
            .any(|accepted| accepted.accepts(bearer_token))
        {
            return Ok(());
        }

        Err("`Authorization` header does not contain the correct `Bearer` token")
    }
}

impl<S> Service<Request> for RequireAuth<S>
where
    S: Service<Request, Response = Response> + Send + 'static,
    S: Send + Sync + 'static,
    S::Future: Send + 'static,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = BoxFuture<'static, Result<Self::Response, Self::Error>>;

    #[inline]
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    #[instrument(skip_all, fields(uri = %req.uri()))]
    fn call(&mut self, req: Request) -> Self::Future {
        debug!("checking the auth");

        let auth_header = req.headers().get(header::AUTHORIZATION);

        match self.check_auth_header(auth_header) {
            Ok(_authorised) => Box::pin(self.inner.call(req)),
            Err(err) => {
                debug!("refused the request: {err}");
                Box::pin(async move { Ok((StatusCode::UNAUTHORIZED, err).into_response()) })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn static_token(token: &str) -> AcceptedToken {
        AcceptedToken::Static(Arc::new(Zeroizing::new(token.to_string())))
    }

    fn accepts(layer: &AuthLayer, authorization: &str) -> bool {
        let header = HeaderValue::from_str(authorization).unwrap();
        layer.layer(()).check_auth_header(Some(&header)).is_ok()
    }

    #[test]
    fn empty_bearer_value_is_refused() {
        let layer = AuthLayer::new(static_token(""));

        assert!(!accepts(&layer, "Bearer"));
        assert!(!accepts(&layer, "Bearer "));
    }

    #[cfg(feature = "jwt")]
    mod jwt {
        use super::*;
        use nym_test_utils::helpers::dummy_ed25519_keypair;
        use std::time::Duration;

        const STATIC_TOKEN: &str = "static-token";
        const LIFETIME: Duration = Duration::from_secs(60);

        fn bearer(value: &str) -> String {
            format!("Bearer {value}")
        }

        fn layer_with_jwt(
            verification_keys: VerificationKeys,
            audience: ed25519::PublicKey,
        ) -> AuthLayer {
            AuthLayer::builder(static_token(STATIC_TOKEN))
                .or(AcceptedToken::Jwt {
                    verification_keys,
                    audience,
                })
                .build()
        }

        #[test]
        fn static_token_is_accepted_beside_the_jwt_mode() {
            let audit_key = dummy_ed25519_keypair(1);
            let orchestrator = dummy_ed25519_keypair(2);

            let layer = layer_with_jwt(
                VerificationKeys::new(vec![*audit_key.public_key()]),
                *orchestrator.public_key(),
            );

            assert!(accepts(&layer, &bearer(STATIC_TOKEN)));
        }

        #[test]
        fn jwt_verifying_against_a_held_key_is_accepted() {
            let other_key = dummy_ed25519_keypair(1);
            let audit_key = dummy_ed25519_keypair(2);
            let orchestrator = dummy_ed25519_keypair(3);

            let layer = layer_with_jwt(
                VerificationKeys::new(vec![*other_key.public_key(), *audit_key.public_key()]),
                *orchestrator.public_key(),
            );
            let token =
                nym_jwt::issue_token(audit_key.private_key(), orchestrator.public_key(), LIFETIME);

            assert!(accepts(&layer, &bearer(&token)));
        }

        #[test]
        fn jwt_is_refused_while_no_key_is_held() {
            let audit_key = dummy_ed25519_keypair(1);
            let orchestrator = dummy_ed25519_keypair(2);

            let verification_keys = VerificationKeys::new(Vec::new());
            let layer = layer_with_jwt(verification_keys.clone(), *orchestrator.public_key());
            let token =
                nym_jwt::issue_token(audit_key.private_key(), orchestrator.public_key(), LIFETIME);

            assert!(!accepts(&layer, &bearer(&token)));
            assert!(accepts(&layer, &bearer(STATIC_TOKEN)));

            verification_keys.store(vec![*audit_key.public_key()]);
            assert!(accepts(&layer, &bearer(&token)));
        }

        #[test]
        fn layer_without_the_jwt_mode_refuses_a_jwt() {
            let audit_key = dummy_ed25519_keypair(1);
            let orchestrator = dummy_ed25519_keypair(2);

            let layer = AuthLayer::new(Arc::new(Zeroizing::new(STATIC_TOKEN.to_string())));
            let token =
                nym_jwt::issue_token(audit_key.private_key(), orchestrator.public_key(), LIFETIME);

            assert!(!accepts(&layer, &bearer(&token)));
        }
    }
}
