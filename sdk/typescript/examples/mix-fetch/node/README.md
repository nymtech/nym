# mixFetch in Node.js

Shows `mixFetch` from `@nymproject/mix-fetch` in Node.js 22 or later. The API is the same as in the browser: the `node` export condition of `@nymproject/mix-tunnel` selects the Node.js build, so the import lines do not change.

`index.mjs` does the following:

1. Brings the tunnel up.
2. Gets the IP address that an echo service sees through the mixnet, and then directly. The two addresses must differ.
3. Sends a JSON POST through the mixnet.
4. Checks that the process opened no direct connection to the echo host while `mixFetch` ran. It uses the `net.client.socket` diagnostics channel, which sees each `net` socket that the main thread opens: fetch, WebSocket, http and https. It does not see UDP or worker threads.

## Run

In your own project:

```sh
npm install @nymproject/mix-fetch
node index.mjs
```

In this repository, the dependency is `workspace:*`, so the local packages must be built first. From the repository root:

```sh
make -C wasm/smolmix
pnpm dev:on
pnpm install --no-frozen-lockfile
pnpm run build:ci:sdk
node sdk/typescript/examples/mix-fetch/node/index.mjs
pnpm dev:off
```

`make -C wasm/smolmix` builds smolmix-wasm. On a machine without `taskset`, such as macOS, run `make -C wasm/smolmix TASKSET=` instead. `pnpm dev:on` adds the SDK packages and the examples to the pnpm workspace, and `pnpm install` links them. `pnpm run build:ci:sdk` builds mix-tunnel, mix-fetch, mix-dns and mix-websocket. `pnpm dev:off` removes them from the workspace again and puts back the lockfile.

The process exits with code 0 when both checks pass. Node.js does not exit by itself after `disconnectMixTunnel()`, because the wasm keeps timers pending, so the example calls `process.exit()`.

See [Run in Node.js](https://nym.com/docs/developers/mix-tunnel/get-started#node-js) for how the Node.js build differs from the browser build.
