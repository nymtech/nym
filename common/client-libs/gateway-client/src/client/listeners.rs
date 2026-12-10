// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use std::fmt::{self, Display, Formatter};
use std::net::IpAddr;
use thiserror::Error;
use url::{Host, Url};

#[derive(Debug, Error, PartialEq, Eq)]
pub enum GatewayListenersError {
    #[error("a gateway needs at least one listener")]
    Empty,
}

/// The listeners of a gateway, in the order a client dials them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayListeners {
    primary: Url,
    others: Vec<Url>,
}

impl GatewayListeners {
    pub fn new(entries: Vec<Url>) -> Result<Self, GatewayListenersError> {
        let mut entries = entries.into_iter();
        let primary = entries.next().ok_or(GatewayListenersError::Empty)?;
        Ok(GatewayListeners {
            primary,
            others: entries.collect(),
        })
    }

    pub fn single(listener: Url) -> Self {
        Self::with_others(listener, Vec::new())
    }

    pub fn with_others(primary: Url, others: Vec<Url>) -> Self {
        GatewayListeners { primary, others }
    }

    pub fn primary(&self) -> &Url {
        &self.primary
    }

    /// The entries after the first, in order.
    pub fn others(&self) -> &[Url] {
        &self.others
    }

    /// Whether the list has a plain `ws://` entry.
    pub fn has_plain_ws(&self) -> bool {
        self.entries().any(|listener| listener.scheme() == "ws")
    }

    pub fn entries(&self) -> impl Iterator<Item = &Url> {
        std::iter::once(&self.primary).chain(self.others.iter())
    }
}

/// The IP address in a listener, or `None` for a hostname listener.
pub fn listener_ip(listener: &Url) -> Option<IpAddr> {
    match listener.host()? {
        Host::Ipv4(ip) => Some(IpAddr::V4(ip)),
        Host::Ipv6(ip) => Some(IpAddr::V6(ip)),
        Host::Domain(_) => None,
    }
}

impl Display for GatewayListeners {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        for (position, listener) in self.entries().enumerate() {
            if position > 0 {
                write!(f, ", ")?;
            }
            write!(f, "{listener}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn urls(raw: &[&str]) -> Vec<Url> {
        raw.iter().map(|url| url.parse().unwrap()).collect()
    }

    #[test]
    fn listeners_keep_their_order() {
        let listeners = GatewayListeners::new(urls(&[
            "wss://[2001:db8::1]:9001",
            "wss://1.2.3.4:9001",
            "wss://gateway.example:9001",
            "ws://[2001:db8::1]:9000",
        ]))
        .unwrap();

        assert_eq!(listeners.primary().as_str(), "wss://[2001:db8::1]:9001/");
        assert_eq!(
            listeners.others(),
            urls(&[
                "wss://1.2.3.4:9001",
                "wss://gateway.example:9001",
                "ws://[2001:db8::1]:9000"
            ])
        );
    }

    #[test]
    fn a_single_listener_has_no_others() {
        let listeners = GatewayListeners::single("ws://1.2.3.4:9000".parse().unwrap());
        assert!(listeners.others().is_empty());
    }

    #[test]
    fn listeners_reject_an_empty_list() {
        assert_eq!(
            GatewayListeners::new(Vec::new()),
            Err(GatewayListenersError::Empty)
        );
    }

    #[test]
    fn listener_ip_reads_both_families_and_none_for_a_hostname() {
        assert_eq!(
            listener_ip(&"wss://[2001:db8::1]:9001".parse().unwrap()),
            Some("2001:db8::1".parse().unwrap())
        );
        assert_eq!(
            listener_ip(&"ws://1.2.3.4:9000".parse().unwrap()),
            Some("1.2.3.4".parse().unwrap())
        );
        assert_eq!(
            listener_ip(&"wss://gateway.example:9001".parse().unwrap()),
            None
        );
    }

    #[test]
    fn a_list_has_plain_ws_only_with_a_ws_entry() {
        let tls_only =
            GatewayListeners::new(urls(&["wss://1.2.3.4:9001", "wss://gateway.example:9001"]))
                .unwrap();
        assert!(!tls_only.has_plain_ws());
        let mixed =
            GatewayListeners::new(urls(&["wss://1.2.3.4:9001", "ws://1.2.3.4:9000"])).unwrap();
        assert!(mixed.has_plain_ws());
    }
}
