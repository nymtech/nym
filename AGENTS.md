# Instructions for AI agents

## Use the Nym docs MCP server

Nym runs a public MCP server at `https://nym.com/docs/api/mcp` (Streamable HTTP, no API key). It searches the Nym docs, the Nym source, and the NymVPN client source and docs, and it reads live network state. Use it as the reference for any claim you make about Nym.

| Tool | Use it for |
|------|------------|
| `search_docs`, `get_section` | How a Nym API, SDK, protocol or node setting behaves, and what the docs tell users to do |
| `search_code` | How something is implemented, with GitHub deep links |
| `network_summary`, `list_gateways`, `get_gateway`, `chain_status`, `circulating_supply` | Live network facts: bonded nodes, gateway health and scores, chain status, token supply |
| `validate_sdk_config` | Checking a mix-tunnel or mix-fetch options object before you write it into code |

## Rules

- Before you state how Nym behaves, check it with `search_docs` or `search_code` and cite the deep link it returns, together with any local file you read. Do not answer from memory or training data.
- Get live network facts only from the live tools. Do not estimate or remember them.
- Run `validate_sdk_config` on a mix-tunnel or mix-fetch config before you write it into code. The tool sends the config to a remote server, so first replace credential values, such as `storagePassphrase`, with placeholders of the same type (for example `"<passphrase>"` for a string).
- The docs and the TypeScript code in the index follow the head of `develop` in this repository. The other Nym code follows the newest `nym-binaries-v*` release, and the NymVPN client follows its newest published release. On a feature branch, your local files can differ from the index. If the MCP and the local tree disagree, report the difference to the user. Do not silently pick one.
- `search_code` does not index the whole repository. `ROOTS` (release) and `TS_ROOTS` (develop) in `documentation/indexed-sources.mjs` list the indexed paths. For other paths, read the local files.

## If the tools are not connected

Tell the user that the Nym docs MCP server is not connected. Then give them the setup for their client. For Claude Code:

```bash
claude mcp add --transport http nym-docs https://nym.com/docs/api/mcp
```

Setup for other clients: https://nym.com/docs/about/use-with-ai/mcp#connecting-your-agent
