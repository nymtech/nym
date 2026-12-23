// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use serde::{Deserialize, Serialize};
use std::net::IpAddr;

/// The IP address families a client dials on a gateway. This is a client setting only: a gateway
/// announces the same addresses whatever its clients select.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    strum::Display,
    strum::EnumString,
    strum::VariantNames,
)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case")]
pub enum AddressFamily {
    #[default]
    Ipv4Only,
    Ipv4AndIpv6,
    Ipv6Only,
}

/// One IP address family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpFamily {
    V4,
    V6,
}

impl IpFamily {
    pub fn contains(self, ip: IpAddr) -> bool {
        match self {
            IpFamily::V4 => ip.is_ipv4(),
            IpFamily::V6 => ip.is_ipv6(),
        }
    }
}

impl AddressFamily {
    /// The families this setting dials, in the order the client dials them.
    pub fn families(self) -> &'static [IpFamily] {
        match self {
            AddressFamily::Ipv4Only => &[IpFamily::V4],
            AddressFamily::Ipv4AndIpv6 => &[IpFamily::V6, IpFamily::V4],
            AddressFamily::Ipv6Only => &[IpFamily::V6],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use strum::VariantNames;

    #[test]
    fn address_family_parses_and_prints_the_serde_names() {
        for (family, name) in [
            (AddressFamily::Ipv4Only, "ipv4-only"),
            (AddressFamily::Ipv4AndIpv6, "ipv4-and-ipv6"),
            (AddressFamily::Ipv6Only, "ipv6-only"),
        ] {
            assert_eq!(family.to_string(), name);
            assert_eq!(name.parse::<AddressFamily>(), Ok(family));
            assert_eq!(
                serde_json::to_string(&family).unwrap(),
                format!("\"{name}\"")
            );
        }
        assert!("ipv6".parse::<AddressFamily>().is_err());
        assert_eq!(
            AddressFamily::VARIANTS,
            ["ipv4-only", "ipv4-and-ipv6", "ipv6-only"]
        );
        assert_eq!(AddressFamily::default(), AddressFamily::Ipv4Only);
    }

    #[test]
    fn ipv4_and_ipv6_dials_ipv6_first() {
        assert_eq!(
            AddressFamily::Ipv4AndIpv6.families(),
            [IpFamily::V6, IpFamily::V4]
        );
        assert!(IpFamily::V6.contains("2001:db8::1".parse().unwrap()));
        assert!(!IpFamily::V6.contains("1.2.3.4".parse().unwrap()));
    }
}
