# @nymproject/mix-dns

Hostname-to-IP resolution over the Nym mixnet. Resolves over DNS-over-HTTPS (DoH), so each lookup is an HTTPS request (TCP plus TLS) to a DoH resolver. The client opens the TLS session to the resolver through the mixnet, and the exit forwards only ciphertext. The resolver sees the exit's IP, not the client's.

## Usage

```ts
import { setupMixTunnel, mixDNS } from '@nymproject/mix-dns';

await setupMixTunnel();

const ip = await mixDNS('example.com');
console.log(ip); // "93.184.216.34"
```

The tunnel is shared with `@nymproject/mix-fetch` and
`@nymproject/mix-websocket` via `@nymproject/mix-tunnel`; calling
`setupMixTunnel` once is enough for all three.

## Consumer build requirements

Ships as raw ESM with a bare `import` of `@nymproject/mix-tunnel`. Use a
bundler that follows package imports (webpack, rollup, parcel, vite,
esbuild).

Runs in any environment exposing `Worker`, `WebAssembly`, `Blob`, and
`URL.createObjectURL`. That covers modern browsers, Electron renderers,
and mobile WebViews (Capacitor, Cordova, Ionic, iOS WKWebView, Android
WebView). Node.js 22 or later also works: the `node` export condition of `@nymproject/mix-tunnel` selects a Node build that runs the wasm on the calling thread. See the mix-tunnel README.
