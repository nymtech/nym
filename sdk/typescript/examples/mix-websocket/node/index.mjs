// MixWebSocket in Node.js 22 or later. The API is the same as in the browser.
//
// The example opens a WSS connection through the mixnet to an echo server, sends a
// message, waits for the echo, and closes the connection.
//
// Run: node index.mjs

import { setupMixTunnel, MixWebSocket, disconnectMixTunnel } from '@nymproject/mix-websocket';

const WS_URL = 'wss://echo.websocket.org';
const MESSAGE = 'hello from Node.js';
const TIMEOUT_MS = 90_000;
const OPEN = 1;

// Rejects after TIMEOUT_MS, so that no step can wait for ever.
const withTimeout = (promise, step) =>
  Promise.race([
    promise,
    new Promise((_, reject) => {
      setTimeout(() => reject(new Error(`${step}: no result within ${TIMEOUT_MS} ms`)), TIMEOUT_MS);
    }),
  ]);

const started = performance.now();
await setupMixTunnel();
console.log(`tunnel ready after ${Math.round(performance.now() - started)} ms`);

const ws = new MixWebSocket(WS_URL);
// opened() resolves on `open`, and also on an `error` before the connection opens.
await withTimeout(ws.opened(), 'connect');
if (ws.readyState !== OPEN) throw new Error(`could not connect to ${WS_URL}`);
console.log(`connected to ${WS_URL}`);

// Start both waits before the send, so that an early event is not missed and an
// early rejection always has a handler.
const echoed = withTimeout(
  new Promise((resolve, reject) => {
    ws.addEventListener('message', (event) => {
      // The server sends a greeting first, so wait for the message that was sent.
      if (event.data === MESSAGE) resolve(event.data);
    });
    ws.addEventListener('error', () => reject(new Error('the WebSocket fired an error event')));
  }),
  'echo',
);
const closed = new Promise((resolve) => {
  ws.addEventListener('close', resolve);
});

await ws.send(MESSAGE);
console.log(`echo: ${await echoed}`);

await ws.close(1000, 'done');
const event = await withTimeout(closed, 'close');
console.log(`closed: code ${event.code}, wasClean ${event.wasClean}`);

await disconnectMixTunnel();
// The wasm keeps timers pending after the disconnect, so the process does not exit by itself.
process.exit(0);
