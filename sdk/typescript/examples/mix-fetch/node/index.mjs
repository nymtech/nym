// mixFetch in Node.js 22 or later. The API is the same as in the browser.
//
// The example brings the tunnel up, compares the IP address that an echo service sees
// through the mixnet and directly, sends a JSON POST through the mixnet, and checks
// that no request to the echo host went around the mixnet.
//
// Run: node index.mjs

import dc from 'node:diagnostics_channel';
import { setupMixTunnel, mixFetch, disconnectMixTunnel } from '@nymproject/mix-fetch';

const ECHO_URL = 'https://api.ipify.org?format=json';
const ECHO_HOST = new URL(ECHO_URL).hostname;
const POST_URL = 'https://httpbin.org/anything';
// The first requests after setup can take several seconds.
const TIMEOUT_MS = 60_000;

// Each `net` socket that the main thread opens is published on the `net.client.socket`
// diagnostics channel. That covers fetch, WebSocket, http and https. mixFetch sends its
// requests through the tunnel, so it opens no direct connection to the destination.
let watching = true;
let bypasses = 0;
dc.subscribe('net.client.socket', ({ socket }) => {
  socket.once('connect', () => {
    // `_host` is the name the socket was opened with. Node.js has no public field for it.
    if (watching && (socket._host === ECHO_HOST || socket.servername === ECHO_HOST)) bypasses += 1;
  });
});

const elapsed = (started) => Math.round(performance.now() - started);

let started = performance.now();
await setupMixTunnel();
console.log(`tunnel ready after ${elapsed(started)} ms`);

started = performance.now();
const viaMixnet = await (await mixFetch(ECHO_URL, { signal: AbortSignal.timeout(TIMEOUT_MS) })).json();
console.log(`IP address seen through the mixnet: ${viaMixnet.ip} (${elapsed(started)} ms)`);

started = performance.now();
const response = await mixFetch(POST_URL, {
  method: 'POST',
  headers: { 'content-type': 'application/json' },
  body: JSON.stringify({ hello: 'mixnet' }),
  signal: AbortSignal.timeout(TIMEOUT_MS),
});
const echo = await response.json();
console.log(`POST through the mixnet: HTTP ${response.status}, the server got ${echo.data} (${elapsed(started)} ms)`);

// The direct request below is the baseline, so it is not a bypass.
watching = false;
started = performance.now();
const direct = await (await fetch(ECHO_URL, { signal: AbortSignal.timeout(TIMEOUT_MS) })).json();
console.log(`IP address seen directly: ${direct.ip} (${elapsed(started)} ms)`);

const differs = viaMixnet.ip !== direct.ip;
console.log(differs ? 'the two IP addresses differ' : 'FAIL: the two IP addresses are the same');
console.log(bypasses === 0 ? `bypass check: no direct connection to ${ECHO_HOST} while mixFetch ran` : `FAIL: ${bypasses} direct connection(s) to ${ECHO_HOST}`);

await disconnectMixTunnel();
// The wasm keeps timers pending after the disconnect, so the process does not exit by itself.
process.exit(differs && bypasses === 0 ? 0 : 1);
