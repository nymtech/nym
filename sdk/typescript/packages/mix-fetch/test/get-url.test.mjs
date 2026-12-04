// Unit check of mixGetUrl's ethers error contract. Loads the wasm but opens no tunnel.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mixGetUrl } from '../dist/index.js';

test('mixGetUrl rejects an already cancelled request with code CANCELLED', async () => {
  const cancelled = {
    cancelled: true,
    addListener() {
      throw new Error('ethers throws here once the request is cancelled');
    },
  };
  const req = { url: 'https://example.com/', method: 'GET', headers: {}, body: null, timeout: 1000 };
  await assert.rejects(mixGetUrl(req, cancelled), (error) => error.code === 'CANCELLED');
});
