# mixDNS in Node.js

Shows `mixDNS` from `@nymproject/mix-dns` in Node.js 22 or later. The API is the same as in the browser.

`index.mjs` resolves a few hostnames through the mixnet, with DNS-over-HTTPS from the exit gateway, and through the system resolver, and prints both results. A CDN can give different addresses to the two resolvers, so the addresses do not have to match.

## Run

In your own project, copy `index.mjs` into the project directory, then:

```sh
npm install @nymproject/mix-dns
node index.mjs
```

In this repository, the dependency is `workspace:*`, so the local packages must be built first. From the repository root:

```sh
make -C wasm/smolmix
pnpm dev:on
pnpm install --no-frozen-lockfile
pnpm run build:ci:sdk
node sdk/typescript/examples/mix-dns/node/index.mjs
pnpm dev:off
```

`make -C wasm/smolmix` builds smolmix-wasm. On a machine without `taskset`, such as macOS, or where the process cannot use CPUs 0-11, such as a container with a restricted CPU set, run `make -C wasm/smolmix TASKSET=` instead. `pnpm dev:on` adds the SDK packages and the examples to the pnpm workspace, and `pnpm install` links them. `pnpm run build:ci:sdk` builds mix-tunnel, mix-fetch, mix-dns and mix-websocket. `pnpm dev:off` removes them from the workspace again and puts back the lockfile.

See [Run in Node.js](https://nym.com/docs/developers/mix-tunnel/get-started#node-js) for how the Node.js build differs from the browser build.
