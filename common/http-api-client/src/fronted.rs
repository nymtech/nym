// Copyright 2023 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Utilities for and implementation of request tunneling

use std::sync::{
    Arc, LazyLock, RwLock,
    atomic::{AtomicBool, Ordering},
};
use tracing::warn;

use crate::{Client, ClientBuilder};

static SHARED_FRONTING_POLICY: LazyLock<Arc<RwLock<FrontPolicy>>> =
    LazyLock::new(|| Arc::new(RwLock::new(FrontPolicy::Off)));

#[derive(Debug, Clone)]
pub(crate) struct Front {
    pub(crate) policy: Arc<RwLock<FrontPolicy>>,
    // whether `OnRetry` currently sends through the fronted pool, shared by clones
    enabled: Arc<AtomicBool>,
}

impl Front {
    /// The same policy with its own pool switch, for a client that does not share its pools.
    pub(crate) fn fresh(&self) -> Self {
        Self {
            policy: self.policy.clone(),
            enabled: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(crate) fn new(policy: FrontPolicy) -> Self {
        Self {
            enabled: Arc::new(AtomicBool::new(false)),
            policy: Arc::new(RwLock::new(policy)),
        }
    }

    pub(crate) fn off() -> Self {
        Self::new(FrontPolicy::Off)
    }

    pub(crate) fn shared() -> Self {
        Self {
            enabled: Arc::new(AtomicBool::new(false)),
            policy: SHARED_FRONTING_POLICY.clone(),
        }
    }

    pub(crate) fn set_policy(&self, policy: FrontPolicy) {
        *self.policy.write().unwrap() = policy;
        self.enabled.store(false, Ordering::Relaxed);
    }

    pub(crate) fn is_enabled(&self) -> bool {
        match *self.policy.read().unwrap() {
            FrontPolicy::Off => false,
            FrontPolicy::OnRetry => self.enabled.load(Ordering::Relaxed),
            FrontPolicy::Always => true,
        }
    }

    // A plain request failed: with `OnRetry` the next request goes through the fronted pool.
    pub(crate) fn retry_enable(&self) {
        if *self.policy.read().unwrap() == FrontPolicy::OnRetry {
            self.enabled.store(true, Ordering::Relaxed);
        }
    }

    // A fronted request failed: with `OnRetry` the next request goes back to the plain pool.
    pub(crate) fn retry_disable(&self) {
        if *self.policy.read().unwrap() == FrontPolicy::OnRetry {
            self.enabled.store(false, Ordering::Relaxed);
        }
    }
}

#[derive(Debug, Default, PartialEq, Clone)]
/// Policy for when to use domain fronting for HTTP requests.
pub enum FrontPolicy {
    /// Always use domain fronting for all requests.
    Always,

    /// Use the plain addresses first. After a failure, alternate between the fronted addresses
    /// and the plain ones, moving to the next address of a pool each time it fails.
    OnRetry,

    /// Never use domain fronting.
    #[default]
    Off,
}

impl ClientBuilder {
    /// Enable and configure request tunneling for API requests. If no front policy is
    /// provided the shared fronting policy will be used.
    pub fn with_fronting(mut self, policy: Option<FrontPolicy>) -> Self {
        let front = if let Some(p) = policy {
            Front::new(p)
        } else {
            Front::shared()
        };

        // Check if any of the supplied urls even support fronting
        if !self.urls.iter().any(|url| url.has_front()) {
            warn!(
                "fronting is enabled, but none of the supplied urls have configured fronting domains: {:?}",
                self.urls
            );
        }

        self.front = front;

        self
    }
}

impl Client {
    /// Set the policy for enabling fronting. If fronting was previously unset this will set it, and
    /// make it possible to enable (i.e [`FrontPolicy::Off`] will not enable it).
    ///
    /// Calling this function sets a custom policy for this client, disconnecting it from the shared
    /// fronting policy -- i.e. changes applied through [`Client::set_shared_front_policy`] will not
    /// be impact this client.
    pub fn set_front_policy(&mut self, policy: FrontPolicy) {
        self.front.set_policy(policy)
    }

    /// Set the fronting policy for this client to follow the shared policy.
    pub fn use_shared_front_policy(&mut self) {
        self.front = Front::shared();
    }

    /// Set the fronting policy for all clients using the shared policy.
    //
    // NOTE: this does not reset the per-instance enabled flag like it will when using
    // [`Front::set_front_policy`]. So if a client is using shared policy with the `OnRetry` policy
    // and this function is used to swap that policy away from and then back to `OnRetry` the
    // fronting will still be enabled. Noting this here just in case this triggers any corner cases
    // down the road.
    pub fn set_shared_front_policy(policy: FrontPolicy) {
        *SHARED_FRONTING_POLICY.write().unwrap() = policy;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ApiClientCore, NO_PARAMS, Url};
    use serial_test::serial;

    impl Front {
        pub(crate) fn policy(&self) -> FrontPolicy {
            self.policy.read().unwrap().clone()
        }
    }

    /// Policy can be set for an independent client and the update is applied properly
    #[test]
    fn set_policy_independent_client() {
        let url1 = Url::new(
            "https://validator.global.ssl.fastly.net",
            Some(vec!["https://yelp.global.ssl.fastly.net"]),
        )
        .unwrap();

        let mut client1 = ClientBuilder::new(url1.clone())
            .unwrap()
            .with_fronting(Some(FrontPolicy::Off))
            .build()
            .unwrap();
        assert!(client1.front.policy() == FrontPolicy::Off);

        let client2 = ClientBuilder::new(url1.clone())
            .unwrap()
            .with_fronting(Some(FrontPolicy::OnRetry))
            .build()
            .unwrap();

        // Ensure that setting the policy for a client it gets properly applied.
        client1.set_front_policy(FrontPolicy::Always);
        assert!(client1.front.policy() == FrontPolicy::Always);

        // ensure that setting the policy in a client NOT using the shared policy does NOT update
        // the policy used by another client.
        assert!(client2.front.policy() == FrontPolicy::OnRetry);

        // Ensure that the policy takes effect and is applied when setting host headers on outgoing
        // requests
        let req = client1
            .create_request(reqwest::Method::GET, &["/"], NO_PARAMS, None::<&()>)
            .unwrap()
            .build()
            .unwrap();

        let expected_host = url1.host_str().unwrap();
        assert!(
            req.headers()
                .get(reqwest::header::HOST)
                .is_some_and(|h| h.to_str().unwrap() == expected_host),
            "{:?} != {:?}",
            expected_host,
            req,
        );

        let expected_front = url1.first_front_str().unwrap();
        assert!(
            req.url()
                .host()
                .is_some_and(|url| url.to_string() == expected_front),
            "{:?} != {:?}",
            expected_front,
            req,
        );
    }

    #[test]
    #[serial]
    fn set_policy_shared_client() {
        // restores the shared policy to whatever it was before this test on scope exit (including
        // on panic/assertion failure), so a leaked mutation can't leak into whichever test the
        // shared-state lock is handed to next.
        struct RestoreFrontPolicy(FrontPolicy);
        impl Drop for RestoreFrontPolicy {
            fn drop(&mut self) {
                *SHARED_FRONTING_POLICY.write().unwrap() = self.0.clone();
            }
        }
        let _restore_policy = RestoreFrontPolicy(SHARED_FRONTING_POLICY.read().unwrap().clone());

        let url1 = Url::new(
            "https://validator.global.ssl.fastly.net",
            Some(vec!["https://yelp.global.ssl.fastly.net"]),
        )
        .unwrap();

        Client::set_shared_front_policy(FrontPolicy::Off);
        assert!(*SHARED_FRONTING_POLICY.read().unwrap() == FrontPolicy::Off);

        let client1 = ClientBuilder::new(url1.clone())
            .unwrap()
            .with_fronting(None)
            .build()
            .unwrap();
        assert!(client1.front.policy() == FrontPolicy::Off);

        let mut client2 = ClientBuilder::new(url1.clone())
            .unwrap()
            .with_fronting(Some(FrontPolicy::Off))
            .build()
            .unwrap();

        // Ensure that setting the shared policy gets properly applied
        Client::set_shared_front_policy(FrontPolicy::Always);
        assert!(client1.front.policy() == FrontPolicy::Always);

        // Setting the shared policy should NOT update clients NOT using the shared policy.
        assert!(client2.front.policy() == FrontPolicy::Off);

        // Ensure that the policy takes effect and is applied when setting host headers on outgoing
        // requests
        let req = client1
            .create_request(reqwest::Method::GET, &["/"], NO_PARAMS, None::<&()>)
            .unwrap()
            .build()
            .unwrap();

        let expected_host = url1.host_str().unwrap();
        assert!(
            req.headers()
                .get(reqwest::header::HOST)
                .is_some_and(|h| h.to_str().unwrap() == expected_host),
            "{:?} != {:?}",
            expected_host,
            req,
        );

        let expected_front = url1.first_front_str().unwrap();
        assert!(
            req.url()
                .host()
                .is_some_and(|url| url.to_string() == expected_front),
            "{:?} != {:?}",
            expected_front,
            req,
        );

        // ensure that setting to the shared policy works
        client2.use_shared_front_policy();
        assert!(client2.front.policy() == FrontPolicy::Always);

        // ensure that if the policy is OnRetry then the `enabled` fields are still independent,
        // despite the policy being shared.
        Client::set_shared_front_policy(FrontPolicy::OnRetry);
        assert!(client1.front.policy() == FrontPolicy::OnRetry);
        assert!(client2.front.policy() == FrontPolicy::OnRetry);

        assert!(!client1.front.is_enabled());
        assert!(!client2.front.is_enabled());

        client1.front.retry_enable();
        assert!(client1.front.is_enabled());
        assert!(!client2.front.is_enabled());

        // leave the shared policy as we found it for whichever test runs next
        Client::set_shared_front_policy(FrontPolicy::Off);
    }

    // sends a real request, which reads the process-wide SHARED_NETWORK_RECONFIGURATION
    // marker - must not run concurrently with tests that mutate it.
    #[tokio::test]
    #[serial]
    async fn nym_api_works() {
        let url1 = Url::new(
            "https://validator.global.ssl.fastly.net",
            Some(vec!["https://yelp.global.ssl.fastly.net"]),
        )
        .unwrap(); // fastly

        // let url2 = FrontedUrl::new(
        //     "https://validator.nymtech.net",
        //     Some(vec!["https://cdn77.com"]),
        // ).unwrap(); // cdn77

        let client = ClientBuilder::new(url1)
            .expect("bad url")
            .with_fronting(Some(FrontPolicy::Always))
            .build()
            .expect("failed to build client");

        let response = client
            .send_request::<_, (), &str, &str>(
                reqwest::Method::GET,
                &["api", "v1", "network", "details"],
                NO_PARAMS,
                None,
            )
            .await
            .expect("failed get request");

        // println!("{response:?}");
        assert_eq!(response.status(), 200);
    }
}

#[cfg(test)]
mod mocked_tests {
    use super::*;
    use crate::{ApiClientCore, HickoryDnsResolver, NO_PARAMS, Url};
    use hickory_resolver::{
        net::{DnsError, NetError, NoRecords},
        proto::{
            op::{Query, ResponseCode},
            rr::{Name as HickoryName, RecordType},
        },
    };
    use reqwest::dns::{Addrs, Name, Resolve, Resolving};
    use serial_test::serial;
    use std::{
        collections::HashMap,
        net::{IpAddr, SocketAddr},
        str::FromStr,
    };

    // sends requests, so `Client::send` reads the process-wide SHARED_NETWORK_RECONFIGURATION
    // marker - must not run concurrently with tests that mutate it.
    #[tokio::test]
    #[serial]
    async fn fallback_on_failure() {
        // `fake-front-1`/`fake-front-2` are pinned to deterministic DNS failures via `MockResolver`
        // below (one NXDOMAIN, one SERVFAIL - exercising both branches of
        // `might_be_network_interference`'s DNS classification) rather than relying on any live DNS
        // infrastructure to keep answering consistently for hostnames that don't exist.
        let url1 = Url::new(
            "https://fake-domain.invalid",
            Some(vec![
                "https://fake-front-1.invalid",
                "https://fake-front-2.invalid",
            ]),
        )
        .unwrap();
        let url2 = Url::new(
            "https://validator.global.ssl.fastly.net",
            Some(vec!["https://yelp.global.ssl.fastly.net"]),
        )
        .unwrap(); // fastly

        let mock_resolver = MockResolver::new()
            .with_nxdomain("fake-front-1.invalid")
            .with_servfail("fake-front-2.invalid");

        let client = ClientBuilder::new_with_urls(vec![url1, url2])
            .expect("bad url")
            .with_fronting(Some(FrontPolicy::Always))
            .dns_resolver(std::sync::Arc::new(mock_resolver))
            .build()
            .expect("failed to build client");

        // Check that the initial configuration has the broken domain and front.
        assert_eq!(client.current_url().host_str(), Some("fake-domain.invalid"));
        assert_eq!(client.current_url_str(), "https://fake-front-1.invalid/",);
        assert_eq!(client.current_front_host(), Some("fake-front-1.invalid"),);

        let result = client
            .send_request::<_, (), &str, &str>(
                reqwest::Method::GET,
                &["api", "v1", "network", "details"],
                NO_PARAMS,
                None,
            )
            .await;
        assert!(result.is_err());

        // Check that the host configuration updated the front on error, staying on the same
        // (still-broken) domain - both fronts belong to it.
        assert_eq!(client.current_url().host_str(), Some("fake-domain.invalid"));
        assert_eq!(client.current_url_str(), "https://fake-front-2.invalid/",);
        assert_eq!(client.current_front_host(), Some("fake-front-2.invalid"),);

        let result = client
            .send_request::<_, (), &str, &str>(
                reqwest::Method::GET,
                &["api", "v1", "network", "details"],
                NO_PARAMS,
                None,
            )
            .await;
        assert!(result.is_err());

        // Check that the host configuration updated the domain and front on error.
        assert_eq!(
            client.current_url().host_str(),
            Some("validator.global.ssl.fastly.net")
        );
        assert_eq!(
            client.current_url_str(),
            "https://yelp.global.ssl.fastly.net/",
        );
        assert_eq!(
            client.current_front_host(),
            Some("yelp.global.ssl.fastly.net"),
        );
    }

    /// Deterministic outcome a [`MockResolver`] returns for one hostname.
    #[derive(Clone)]
    enum MockOutcome {
        /// Resolve to these addresses, as if the lookup succeeded.
        #[allow(dead_code)]
        Addrs(Vec<IpAddr>),
        /// Fail as a clean NXDOMAIN (the domain does not exist).
        NxDomain,
        /// Fail as a SERVFAIL (the server could not process the query).
        ServFail,
    }

    /// A [`Resolve`] implementation for tests that need a specific, deterministic DNS outcome
    /// for one or more hostnames without depending on any live DNS infrastructure for them.
    ///
    /// Any hostname not explicitly configured falls through to a real (independent, non-shared)
    /// resolver, so a test can mock only the hosts it cares about (e.g. hosts standing in for a
    /// network failure) while still reaching the network for the rest (e.g. a host the test
    /// expects to actually succeed against).
    struct MockResolver {
        outcomes: HashMap<String, MockOutcome>,
        fallback: HickoryDnsResolver,
    }

    impl MockResolver {
        fn new() -> Self {
            Self {
                outcomes: HashMap::new(),
                fallback: HickoryDnsResolver::thread_resolver(),
            }
        }

        fn with_nxdomain(mut self, host: &str) -> Self {
            self.outcomes
                .insert(host.to_string(), MockOutcome::NxDomain);
            self
        }

        fn with_servfail(mut self, host: &str) -> Self {
            self.outcomes
                .insert(host.to_string(), MockOutcome::ServFail);
            self
        }

        #[allow(dead_code)]
        fn with_addrs(mut self, host: &str, addrs: Vec<IpAddr>) -> Self {
            self.outcomes
                .insert(host.to_string(), MockOutcome::Addrs(addrs));
            self
        }
    }

    /// Wraps a [`NetError`] the same way the real resolver does (see `dns::ResolveError`), so it
    /// reaches [`crate::might_be_network_interference`] in exactly the shape a genuine DNS
    /// failure takes: a `crate::ResolveError::ResolveError(NetError)`, one `.source()` hop below
    /// the `reqwest::Error` the client actually sees.
    fn mock_dns_error(net_err: NetError) -> Box<dyn std::error::Error + Send + Sync> {
        Box::new(crate::ResolveError::ResolveError(net_err))
    }

    impl Resolve for MockResolver {
        fn resolve(&self, name: Name) -> Resolving {
            let host = name.as_str().to_string();
            match self.outcomes.get(&host) {
                Some(MockOutcome::Addrs(addrs)) => {
                    let addrs = addrs.clone();
                    Box::pin(async move {
                        let addrs: Addrs =
                            Box::new(addrs.into_iter().map(|ip| SocketAddr::new(ip, 0)));
                        Ok(addrs)
                    })
                }
                Some(MockOutcome::NxDomain) => {
                    // the exact query contents don't matter to `NetError::is_nx_domain()`, only
                    // the response code does, but a real `Query` is required to build one.
                    let query = HickoryName::from_str(&host)
                        .map(|name| Query::query(name, RecordType::A))
                        .unwrap_or_default();
                    let err = mock_dns_error(NetError::Dns(DnsError::NoRecordsFound(
                        NoRecords::new(Box::new(query), ResponseCode::NXDomain),
                    )));
                    Box::pin(async move { Err(err) })
                }
                Some(MockOutcome::ServFail) => {
                    let err = mock_dns_error(NetError::Dns(DnsError::ResponseCode(
                        ResponseCode::ServFail,
                    )));
                    Box::pin(async move { Err(err) })
                }
                None => self.fallback.resolve(name),
            }
        }
    }
}
