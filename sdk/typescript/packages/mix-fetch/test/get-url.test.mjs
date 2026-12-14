// Unit checks of mixGetUrl's ethers error contract and of mixFetch's abort handling.
// Loads the wasm but opens no tunnel.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mixFetch, mixGetUrl } from '../dist/index.js';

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

test('mixGetUrl refuses credentials over plain HTTP unless ethers allows it', async () => {
  const req = {
    url: 'http://example.com/',
    method: 'GET',
    headers: { authorization: 'Basic dTpw' },
    body: null,
    timeout: 1000,
    credentials: 'u:p',
    allowInsecureAuthentication: false,
  };
  await assert.rejects(mixGetUrl(req), (error) => error.code === 'UNSUPPORTED_OPERATION');
});

test('an abort while mixFetch reads the request body rejects with the abort reason', async () => {
  // A body stream that never ends, so the body read never finishes.
  const request = new Request('https://example.com/', {
    method: 'POST',
    body: new ReadableStream({ start() {} }),
    duplex: 'half',
  });
  const controller = new AbortController();
  const reason = new Error('stop');
  setTimeout(() => controller.abort(reason), 50);
  await assert.rejects(mixFetch(request, { signal: controller.signal }), (error) => error === reason);
});
