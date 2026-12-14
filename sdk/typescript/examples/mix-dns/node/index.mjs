// mixDNS in Node.js 22 or later. The API is the same as in the browser.
//
// The example resolves a few hostnames through the mixnet, with DNS-over-HTTPS from the
// exit gateway, and through the system resolver. A CDN can give different addresses to
// the two resolvers, so the addresses do not have to match.
//
// Run: node index.mjs

import { lookup } from 'node:dns/promises';
import { setupMixTunnel, mixDNS, disconnectMixTunnel } from '@nymproject/mix-dns';

const HOSTS = ['example.com', 'nym.com', 'wikipedia.org'];

const started = performance.now();
// To use a different DoH resolver: setupMixTunnel({ dohEndpoints: ['https://9.9.9.9/dns-query'] })
await setupMixTunnel();
console.log(`tunnel ready after ${Math.round(performance.now() - started)} ms`);

let failures = 0;
for (const host of HOSTS) {
  try {
    const viaMixnet = await mixDNS(host);
    // mixDNS returns an IPv4 address when one exists, so ask the system resolver for IPv4 too.
    const { address: viaSystem } = await lookup(host, { family: 4 });
    console.log(`${host}: ${viaMixnet} through the mixnet, ${viaSystem} from the system resolver`);
  } catch (error) {
    // A lookup through the mixnet can time out. The next lookup can still work.
    failures += 1;
    console.log(`${host}: FAIL: ${error.message}`);
  }
}

await disconnectMixTunnel();
// The wasm keeps timers pending after the disconnect, so the process does not exit by itself.
process.exit(failures === 0 ? 0 : 1);
