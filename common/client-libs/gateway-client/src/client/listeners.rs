// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use crate::client::config::Connection;
use std::fmt::{self, Display, Formatter};
use std::net::IpAddr;
use std::time::Duration;
use thiserror::Error;
use url::{Host, Url};

#[derive(Debug, Error, PartialEq, Eq)]
pub enum GatewayListenersError {
    #[error("a gateway needs at least one listener")]
    Empty,

    #[error(
        "a gateway has at most {} listeners, got {count}",
        GatewayListeners::MAX_ENTRIES
    )]
    TooMany { count: usize },
}

/// The listeners of a gateway, in the order a client dials them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayListeners {
    primary: Url,
    others: Vec<Url>,
}

impl GatewayListeners {
    /// Two IP addresses and a hostname, over `wss://` and over `ws://`.
    pub const MAX_ENTRIES: usize = 6;

    pub fn new(entries: Vec<Url>) -> Result<Self, GatewayListenersError> {
        if entries.len() > Self::MAX_ENTRIES {
            return Err(GatewayListenersError::TooMany {
                count: entries.len(),
            });
        }
        let mut entries = entries.into_iter();
        let primary = entries.next().ok_or(GatewayListenersError::Empty)?;
        Ok(GatewayListeners {
            primary,
            others: entries.collect(),
        })
    }

    pub fn single(listener: Url) -> Self {
        GatewayListeners {
            primary: listener,
            others: Vec::new(),
        }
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

    pub fn len(&self) -> usize {
        1 + self.others.len()
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    /// The entries for which `keep` is true, in the same order, or `None` when none is left.
    pub fn filtered(&self, mut keep: impl FnMut(&Url) -> bool) -> Option<Self> {
        let kept: Vec<Url> = self.entries().filter(|url| keep(url)).cloned().collect();
        Self::new(kept).ok()
    }

    /// The time limit for one connection attempt to `listener`, from the TCP connect to the end
    /// of the WebSocket upgrade.
    pub fn connect_timeout(&self, listener: &Url, connection: &Connection) -> Duration {
        // a list with entries of both address families comes from the `IPv4 and IPv6` setting:
        // a short limit on its IPv6 entries keeps a host with broken IPv6 from waiting long
        // before it tries IPv4
        let has_ipv4_entry = self
            .entries()
            .any(|url| matches!(url.host(), Some(Host::Ipv4(_))));
        if has_ipv4_entry && matches!(listener.host(), Some(Host::Ipv6(_))) {
            connection.ipv6_listener_connect_timeout
        } else {
            connection.listener_connect_timeout
        }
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
    fn listeners_reject_an_empty_or_too_long_list() {
        assert_eq!(
            GatewayListeners::new(Vec::new()),
            Err(GatewayListenersError::Empty)
        );
        let seven = vec!["ws://1.2.3.4:9000".parse().unwrap(); 7];
        assert_eq!(
            GatewayListeners::new(seven),
            Err(GatewayListenersError::TooMany { count: 7 })
        );
    }

    #[test]
    fn filtered_listeners_keep_the_order_and_can_be_empty() {
        let listeners =
            GatewayListeners::new(urls(&["wss://1.2.3.4:9001", "ws://1.2.3.4:9000"])).unwrap();
        let tls_only = listeners.filtered(|url| url.scheme() == "wss").unwrap();
        assert_eq!(tls_only.entries().count(), 1);
        assert!(listeners.filtered(|_| false).is_none());
    }

    #[test]
    fn ipv6_entries_get_the_short_limit_only_next_to_an_ipv4_entry() {
        let connection = Connection::default();
        let dual = GatewayListeners::new(urls(&[
            "wss://[2001:db8::1]:9001",
            "wss://1.2.3.4:9001",
            "wss://gateway.example:9001",
        ]))
        .unwrap();
        let [ipv6, ipv4, hostname] = urls(&[
            "wss://[2001:db8::1]:9001",
            "wss://1.2.3.4:9001",
            "wss://gateway.example:9001",
        ])
        .try_into()
        .unwrap();
        assert_eq!(
            dual.connect_timeout(&ipv6, &connection),
            connection.ipv6_listener_connect_timeout
        );
        assert_eq!(
            dual.connect_timeout(&ipv4, &connection),
            connection.listener_connect_timeout
        );
        assert_eq!(
            dual.connect_timeout(&hostname, &connection),
            connection.listener_connect_timeout
        );

        let ipv6_only = GatewayListeners::new(urls(&[
            "wss://[2001:db8::1]:9001",
            "wss://gateway.example:9001",
        ]))
        .unwrap();
        assert_eq!(
            ipv6_only.connect_timeout(&ipv6, &connection),
            connection.listener_connect_timeout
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
