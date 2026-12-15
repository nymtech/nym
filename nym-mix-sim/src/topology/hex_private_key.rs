// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Serde codec for the sphinx private keys a topology file carries, as hex.
//!
//! Private keys only reach a file here because a simulated topology is generated and thrown away;
//! nothing outside the simulator needs to write one.

use nym_crypto::asymmetric::x25519::PrivateKey;
use serde::{Deserialize, Deserializer, Serializer};

pub fn serialize<S: Serializer>(key: &PrivateKey, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&hex::encode(key.as_bytes()))
}

pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<PrivateKey, D::Error> {
    let s = String::deserialize(deserializer)?;
    let bytes = hex::decode(s).map_err(serde::de::Error::custom)?;
    PrivateKey::from_bytes(&bytes).map_err(serde::de::Error::custom)
}
