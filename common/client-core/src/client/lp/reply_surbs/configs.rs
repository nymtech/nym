// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use super::holding_queue::HoldingQueueConfig;
use super::store::ReplySurbStoreConfig;
use super::supply::ReplySurbSupplyConfig;

/// Both sides' default values, computed when a client or a provider starts.
#[derive(Clone, Copy)]
pub struct ReplySurbConfigs {
    /// Alice's values; a provider has no use for them.
    pub supply: ReplySurbSupplyConfig,

    pub store: ReplySurbStoreConfig,

    pub holding_queue: HoldingQueueConfig,
}

impl ReplySurbConfigs {
    /// The defaults for batches of `batch_size` SURBs, with `byte_cap` over the store's piles and,
    /// separately, over the holding queues.
    pub fn new(batch_size: usize, byte_cap: usize) -> Self {
        let ceiling = ReplySurbSupplyConfig::DEFAULT_CEILING.next_multiple_of(batch_size);
        // a quarter of the ceiling, in whole batches
        let low_threshold = ceiling.div_ceil(4).next_multiple_of(batch_size);

        ReplySurbConfigs {
            supply: ReplySurbSupplyConfig {
                batch_size,
                ceiling,
                issue_rate_cap: ceiling,
                opener: ReplySurbSupplyConfig::DEFAULT_OPENER_BATCHES * batch_size,
                top_up_size: low_threshold,
                top_up_max_delay: ReplySurbSupplyConfig::DEFAULT_TOP_UP_MAX_DELAY,
                silence_push_first_wait: ReplySurbSupplyConfig::DEFAULT_SILENCE_PUSH_FIRST_WAIT,
                silence_push_max_wait: ReplySurbSupplyConfig::DEFAULT_SILENCE_PUSH_MAX_WAIT,
                silence_push_run: ReplySurbSupplyConfig::DEFAULT_SILENCE_PUSH_RUN,
                idle_timeout: ReplySurbSupplyConfig::DEFAULT_IDLE_TIMEOUT,
            },
            store: ReplySurbStoreConfig {
                low_threshold,
                per_tag_cap: ceiling,
                byte_cap,
            },
            holding_queue: HoldingQueueConfig {
                queue_bound: ceiling,
                hold_limit: HoldingQueueConfig::DEFAULT_HOLD_LIMIT,
                byte_cap,
            },
        }
    }
}
