// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use nym_lp_data::PipelinePayload;

/// How many bytes a value takes up, for budgets counted in bytes.
pub trait ByteSize {
    fn byte_size(&self) -> usize;
}

impl<Opts> ByteSize for PipelinePayload<Opts> {
    fn byte_size(&self) -> usize {
        self.data.data.len()
    }
}
