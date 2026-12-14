// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use url::Url;

/// The listeners of a gateway, in the order a client dials them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayListeners {
    primary: Url,
    others: Vec<Url>,
}

impl GatewayListeners {
    /// `None` for an empty list: a gateway needs at least one listener.
    pub fn new(entries: Vec<Url>) -> Option<Self> {
        let mut entries = entries.into_iter();
        let primary = entries.next()?;
        Some(GatewayListeners {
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

    pub fn others(&self) -> &[Url] {
        &self.others
    }

    pub fn has_plain_ws(&self) -> bool {
        self.entries().any(|listener| listener.scheme() == "ws")
    }

    pub fn entries(&self) -> impl Iterator<Item = &Url> {
        std::iter::once(&self.primary).chain(self.others.iter())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn urls(raw: &[&str]) -> Vec<Url> {
        raw.iter().map(|url| url.parse().unwrap()).collect()
    }

    #[test]
    fn listeners_reject_an_empty_list() {
        assert_eq!(GatewayListeners::new(Vec::new()), None);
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
