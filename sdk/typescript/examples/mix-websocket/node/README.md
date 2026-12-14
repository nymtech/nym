# MixWebSocket in Node.js

Shows `MixWebSocket` from `@nymproject/mix-websocket` in Node.js 22 or later. The API is the same as in the browser.

`index.mjs` opens a WSS connection through the mixnet to `wss://echo.websocket.org`, sends a message, waits for the echo, and closes the connection with code 1000.

## Run

In your own project:

```sh
npm install @nymproject/mix-websocket
node index.mjs
```

In this repository, the dependency is `workspace:*`, so the local packages must be built first. From the repository root:

```sh
make -C wasm/smolmix
pnpm dev:on
pnpm install --no-frozen-lockfile
pnpm run build:ci:sdk
node sdk/typescript/examples/mix-websocket/node/index.mjs
pnpm dev:off
```

`make -C wasm/smolmix` builds smolmix-wasm. `pnpm dev:on` adds the SDK packages and the examples to the pnpm workspace, and `pnpm install` links them. `pnpm run build:ci:sdk` builds mix-tunnel, mix-fetch, mix-dns and mix-websocket. `pnpm dev:off` removes them from the workspace again and puts back the lockfile.

Node.js 22 has no global `CloseEvent`. The Node.js build of `@nymproject/mix-tunnel` adds one, so the `close` event has `code`, `reason` and `wasClean` as in the browser. See [Run in Node.js](https://nym.com/docs/developers/mix-tunnel/get-started#node-js).
