// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use std::time::Duration;

use rand::Rng;
use rand_distr::{Distribution, Exp1};

/// Mean of the per-hop delay a sphinx packet carries for each mix node.
pub const MIX_DELAY_MEAN: Duration = Duration::from_millis(50);

/// Mean gap between two packets on a client's main sending loop.
pub const SENDING_DELAY_MEAN: Duration = Duration::from_millis(20);

/// Mean gap between two packets on a client's secondary cover-traffic loop.
pub const COVER_TRAFFIC_DELAY_MEAN: Duration = Duration::from_millis(200);

/// A delay drawn from the exponential distribution with the given `mean`.
pub fn exponential_delay(rng: &mut impl Rng, mean: Duration) -> Duration {
    let sample: f64 = Exp1.sample(rng);
    mean.mul_f64(sample) // this actually works for an exponential huh
}
