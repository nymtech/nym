# Nym: Specifications

The `nym` repository holds the Nym privacy platform: the `nym-node` binary (mix node, entry gateway and exit gateway), the clients and SDKs, the Nyx contracts, and the services that run the network around them. This tree holds the specification material of the repository in the codex taxonomy. Its first page came from the OpenSpec `overview` spec. The requirements stay in `openspec/specs/`. Every leaf section exists, as the taxonomy requires; a section with no content holds a stub README that names the sources that would fill it. The format is defined in nymtech/codex, `codex/taxonomy/README.md`.

## Intent

### 1. [Overview](intent/overview/)
What the node status system is: a service, its agents and the gateway probe, which together measure the health of gateways and mixnet nodes and publish the results.
