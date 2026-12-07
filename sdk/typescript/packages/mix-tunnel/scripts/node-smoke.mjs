// Live smoke test of the Node.js build, for the release gate: bring the tunnel up on the
// mainnet mixnet, fetch an IP echo service through it, and check that the exit IP differs
// from this machine's IP.
import { setupMixTunnel, getMixTunnel, disconnectMixTunnel } from '@nymproject/mix-tunnel';

const ECHO = 'https://api.ipify.org?format=json';

const started = Date.now();
await setupMixTunnel();
console.log(`tunnel ready after ${Date.now() - started} ms`);

const tunnel = await getMixTunnel();
const raw = await tunnel.mixFetch(ECHO, {});
if (raw.status !== 200) {
  console.error(`mixnet request returned HTTP ${raw.status}`);
  process.exit(1);
}
const viaMixnet = JSON.parse(new TextDecoder().decode(raw.body)).ip;
const directRes = await fetch(ECHO);
if (directRes.status !== 200) {
  console.error(`direct request returned HTTP ${directRes.status}`);
  process.exit(1);
}
const direct = (await directRes.json()).ip;
console.log(`exit IP ${viaMixnet}, direct IP ${direct}`);
if (typeof direct !== 'string' || direct === '') {
  console.error(`direct request returned no IP: ${direct}`);
  process.exit(1);
}

await disconnectMixTunnel();
if (typeof viaMixnet !== 'string' || viaMixnet === '' || viaMixnet === direct) {
  console.error(`the request did not leave through the mixnet: exit IP ${viaMixnet}, direct IP ${direct}`);
  process.exit(1);
}
// The wasm leaves timers pending after disconnect, so exit explicitly.
process.exit(0);
