/*
 * Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
 * SPDX-License-Identifier: GPL-3.0-only
 */

-- ---------------------------------------------------------------------------
-- agent_address: the agent a one-hop testrun was handed to
-- ---------------------------------------------------------------------------

-- The ipv4 mixnet address the agent announced, ip and port, since agents on one host share the ip.
-- Written on the in-progress row when the work is handed out, and carried onto the completed row
-- when its result arrives.
--
-- NULL on every row written before this column existed: which agent ran those tests was never
-- recorded, and a guess would blame the wrong agent.
ALTER TABLE testrun_in_progress ADD COLUMN agent_address TEXT;

ALTER TABLE mixnode_liveness_testrun ADD COLUMN agent_address TEXT;

ALTER TABLE gateway_liveness_testrun ADD COLUMN agent_address TEXT;

ALTER TABLE mixnode_stress_testrun ADD COLUMN agent_address TEXT;

ALTER TABLE gateway_stress_testrun ADD COLUMN agent_address TEXT;
