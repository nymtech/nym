// Offline check of the Node.js build, for PR CI: the package resolves to the Node bundle,
// the wasm loads, and the tunnel reports its pre-setup state. No network access.
import { fileURLToPath } from 'node:url';

const resolved = fileURLToPath(import.meta.resolve('@nymproject/mix-tunnel'));
if (!resolved.endsWith('/dist/node/node.js')) {
  console.error(`@nymproject/mix-tunnel resolved to ${resolved}, expected dist/node/node.js`);
  process.exit(1);
}

const { getTunnelState } = await import('@nymproject/mix-tunnel');
const state = await getTunnelState();
if (state.state !== 'connecting') {
  console.error(`expected tunnel state "connecting" before setup, got ${JSON.stringify(state)}`);
  process.exit(1);
}

console.log(`ok: ${resolved} loads, tunnel state ${state.state}`);
process.exit(0);
