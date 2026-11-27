// THE canonical list of source trees the documentation is indexed against.
//
// This is deliberately at the root of `documentation/` rather than buried in a
// build script, because it decides more than it looks like it does:
//
//   1. `search_code` on the MCP server can only cite a path inside this list, so
//      an agent asking "how is X implemented" gets nothing for anything outside
//      it.
//   2. Docs-vs-code checking can only compare prose against code it can see, so
//      this list is the boundary of what the documentation can be held to.
//
// A crate missing from here fails silently in both directions: no error, just
// answers that quietly do not mention it.
//
// Widening is cheap to write and not cheap to run: the next store write embeds
// every newly covered file, and every `search_code` query scans the code shard.
// Add a root because the documentation describes it, not because it exists.
//
// Paths are repo-relative. The store write walks these roots in the newest
// release's checkout, so a new root has chunks only from the first release that
// holds it; until then the coverage checks fail for it. A root that does not
// exist on a given checkout is skipped rather than failing the walk.
//
// Each root needs a `path` probe in `mcp-probes/retrieval.json`, and the same
// list in that file's `store.roots`; `lib/retrieval/index-coverage.test.ts` fails
// until both match. After the next store write, `scripts/check-mcp-server.sh
// <deployment>` asserts that every root here is citable, and the store checks of
// retrieval-indexer's mcp-checks count the chunks under each root.

export const ROOTS = [
  // Standalone crates
  'smolmix',
  'smoldvpn',

  // SDKs and the wasm packages built from them
  'sdk/rust',
  'sdk/typescript/packages',
  'sdk/typescript/examples',
  'sdk/ffi',
  'wasm/smolmix',
  'wasm/client',
  'wasm/zknym-lib',

  // Packet format and the userspace stack the tunnel is built on
  'common/nymsphinx',
  'common/smol-core',

  // Core client internals, behind every "what does the client do" claim
  'common/client-core',
  'common/client-libs',
  'clients/native',
  'clients/socks5',

  // Exit services: what each one sees is a load-bearing claim in the threat model
  'service-providers/ip-packet-router',
  'service-providers/network-requester',

  // Gateway protocol and bandwidth credentials
  'common/gateway-requests',
  'common/credentials',

  // Node implementation, for the operator docs
  'nym-node',
];
