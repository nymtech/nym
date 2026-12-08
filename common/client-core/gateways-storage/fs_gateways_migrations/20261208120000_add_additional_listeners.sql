/*
 * Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
 * SPDX-License-Identifier: Apache-2.0
 */

-- listeners 3 to 6, separated by single spaces; gateway_listener and fallback_listener stay the
-- first two, so an older client still reads a valid pair
ALTER TABLE remote_gateway_details ADD COLUMN additional_listeners TEXT;
