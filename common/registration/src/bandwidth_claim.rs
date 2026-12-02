// Copyright 2025 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use nym_credentials_interface::{
    BandwidthCredential, CredentialSpendingData, TicketType, UnknownTicketType,
};
use serde::{Deserialize, Serialize};

/// A credential attached to a dVPN registration, with the ticket type it pays for.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct BandwidthClaim {
    pub credential: BandwidthCredential,
    pub kind: TicketType,
}

impl TryFrom<CredentialSpendingData> for BandwidthClaim {
    type Error = UnknownTicketType;

    fn try_from(credential: CredentialSpendingData) -> Result<Self, Self::Error> {
        Ok(BandwidthClaim {
            kind: TicketType::try_from_encoded(credential.payment.t_type)?,
            credential: BandwidthCredential::from(credential),
        })
    }
}
