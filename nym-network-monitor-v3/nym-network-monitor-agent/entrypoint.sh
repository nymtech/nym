#!/bin/sh

DEFAULT_ARGS="run-agent --orchestrator-address \"${NETWORK_MONITOR_AGENT_SERVER_ADDRESS}:${NETWORK_MONITOR_AGENT_SERVER_PORT}\""
ARGS=${NETWORK_MONITOR_AGENT_ARGS:-${DEFAULT_ARGS}}

# replace this shell with the agent, so a stop signal sent to the container reaches the agent itself.
# the arguments are not printed: they may carry the orchestrator token
eval "exec /nym/nym-network-monitor-agent ${ARGS}"
