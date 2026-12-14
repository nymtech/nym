// Offline check of the Node.js build, for PR CI: the package resolves to the Node bundle,
// the wasm loads, and the tunnel reports its pre-setup state. No network access.
import { fileURLToPath } from 'node:url';

const resolved = fileURLToPath(import.meta.resolve('@nymproject/mix-tunnel'));
if (!resolved.endsWith('/dist/node/node.js')) {
  console.error(`@nymproject/mix-tunnel resolved to ${resolved}, expected dist/node/node.js`);
  process.exit(1);
}

// Node.js 22 has no global CloseEvent, and the Node entry adds one. Remove the global, so
// that this check covers the added class on every Node.js version. (It no longer checks
// that a native CloseEvent is left alone; the entry only adds one when it is missing.)
delete globalThis.CloseEvent;

const { getTunnelState } = await import('@nymproject/mix-tunnel');

// gloo-net relies on this: a dispatched CloseEvent reaches a `once` close listener, which
// then removes itself, so that a later close event does not call it again.
if (typeof CloseEvent !== 'function') {
  console.error('the Node entry did not add a global CloseEvent');
  process.exit(1);
}
const target = new EventTarget();
let calls = 0;
let received;
target.addEventListener('close', (event) => { calls += 1; received = event; }, { once: true });
target.dispatchEvent(new CloseEvent('close', { code: 1000, reason: 'done', wasClean: true }));
target.dispatchEvent(new CloseEvent('close', { code: 1006 }));
if (calls !== 1 || !(received instanceof Event) || received.code !== 1000 || received.reason !== 'done' || received.wasClean !== true) {
  console.error(`the added CloseEvent does not work as gloo-net needs: ${calls} calls, code ${received?.code}`);
  process.exit(1);
}
const state = await getTunnelState();
if (state.state !== 'connecting') {
  console.error(`expected tunnel state "connecting" before setup, got ${JSON.stringify(state)}`);
  process.exit(1);
}

console.log(`ok: ${resolved} loads, tunnel state ${state.state}`);
process.exit(0);
