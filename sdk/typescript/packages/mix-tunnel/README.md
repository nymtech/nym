# @nymproject/mix-tunnel

Shared mixnet tunnel lifecycle for the smolmix-based SDKs.

This package owns the single Web Worker that hosts `@nymproject/smolmix-wasm`,
so that `@nymproject/mix-fetch`, `@nymproject/mix-dns`, and
`@nymproject/mix-websocket` all share one IPR connection, one smoltcp stack,
and one DNS cache.

Most consumers will not import this directly: import a feature package and
the tunnel comes along.

## Direct usage

```ts
import { setupMixTunnel, disconnectMixTunnel, getTunnelState } from '@nymproject/mix-tunnel';

await setupMixTunnel({ debug: true });

const state = await getTunnelState(); // { state: 'ready' }

// ... use mix-fetch / mix-dns / mix-websocket here ...

await disconnectMixTunnel();
```

## Node.js

Node.js 22 or later loads a separate build through the `node` export condition (`dist/node/node.js`, with the `.wasm` file next to it). The import lines and the API do not change. The Node build differs from the browser build:

- It runs the wasm on the calling thread, not in a Web Worker, and `proxy` passes callbacks through as they are.
- It stores client keys and gateway registration in an in-memory IndexedDB (`fake-indexeddb`), so each process starts with a new identity.
- After `disconnectMixTunnel()` the process does not exit by itself: wasmtimer leaves JS timeouts of up to about 3 hours pending. Call `process.exit()` when a script is done.

## Layout

```
mix-tunnel
  + (owns the Web Worker)
  + (loads smolmix-wasm)
  + exposes Comlink API to:
      |
      +---+--------+----------+
      |            |          |
  mix-fetch    mix-dns    mix-websocket
```

The feature packages call `getMixTunnel()` and invoke the same Comlinked
handle, so the underlying tunnel is shared.
