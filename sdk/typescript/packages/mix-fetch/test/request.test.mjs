// Unit checks of the fetch() argument handling. No network access.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { pickSignal, toMixRequest, toResponse, withSignal } from '../dist/request.js';

const decode = (bytes) => new TextDecoder().decode(bytes);

test('a string URL with no init is a GET with no headers', async () => {
  assert.deepEqual(await toMixRequest('https://example.com/'), {
    url: 'https://example.com/',
    init: { method: 'GET', headers: {}, body: undefined },
  });
});

test('a URL object, a Headers instance and a pairs array become plain values', async () => {
  const fromHeaders = await toMixRequest(new URL('https://example.com/a?b=1'), {
    method: 'post',
    headers: new Headers({ 'Content-Type': 'application/json', 'X-Two': 'b' }),
    body: '{}',
  });
  assert.deepEqual(fromHeaders, {
    url: 'https://example.com/a?b=1',
    init: { method: 'POST', headers: { 'content-type': 'application/json', 'x-two': 'b' }, body: '{}' },
  });

  const fromPairs = await toMixRequest('https://example.com/', { headers: [['X-One', 'a']] });
  assert.deepEqual(fromPairs.init.headers, { 'x-one': 'a' });
});

test('signal and other init fields do not reach the wasm', async () => {
  const { init } = await toMixRequest('https://example.com/', {
    signal: new AbortController().signal,
    credentials: 'include',
    redirect: 'manual',
  });
  assert.deepEqual(Object.keys(init).sort(), ['body', 'headers', 'method', 'redirect']);
  assert.equal(init.redirect, 'manual');
});

test('a Request supplies url, method, headers, body and redirect', async () => {
  const request = new Request('https://example.com/rpc', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: '{"id":1}',
    redirect: 'error',
  });
  const { url, init } = await toMixRequest(request);
  assert.equal(url, 'https://example.com/rpc');
  assert.equal(init.method, 'POST');
  assert.equal(init.headers['content-type'], 'application/json');
  assert.equal(decode(init.body), '{"id":1}');
  assert.equal(init.redirect, 'error');
});

test('init overrides the Request it is given with', async () => {
  const request = new Request('https://example.com/', { method: 'POST', body: 'a', headers: { 'x-a': '1' } });
  const { init } = await toMixRequest(request, { method: 'PUT', headers: { 'x-b': '2' }, body: 'b' });
  assert.equal(init.method, 'PUT');
  assert.deepEqual(init.headers, { 'x-b': '2', 'content-type': 'text/plain;charset=UTF-8' });
  assert.equal(init.body, 'b');
});

test('a null init body keeps the Request body, as in fetch()', async () => {
  const request = new Request('https://example.com/', { method: 'POST', body: 'kept' });
  const { init } = await toMixRequest(request, { body: null });
  assert.equal(decode(init.body), 'kept');
});

test('a string body gets the same default content type as in fetch()', async () => {
  const plain = await toMixRequest('https://example.com/', { method: 'POST', body: 'x' });
  assert.equal(plain.init.headers['content-type'], 'text/plain;charset=UTF-8');
  const json = await toMixRequest('https://example.com/', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: '{}',
  });
  assert.equal(json.init.headers['content-type'], 'application/json');
});

test('a GET or HEAD request with a body is rejected, as in fetch()', async () => {
  await assert.rejects(toMixRequest('https://example.com/', { body: 'x' }), TypeError);
  await assert.rejects(toMixRequest('https://example.com/', { method: 'HEAD', body: 'x' }), TypeError);
});

test('a Request-shaped object from another implementation is read as a Request', async () => {
  const foreign = {
    url: 'https://example.com/rpc',
    method: 'POST',
    headers: new Headers({ 'x-a': '1' }),
    redirect: 'follow',
    body: {},
    arrayBuffer: async () => new TextEncoder().encode('{}').buffer,
  };
  const { url, init } = await toMixRequest(foreign);
  assert.equal(url, 'https://example.com/rpc');
  assert.equal(init.method, 'POST');
  assert.equal(init.headers['x-a'], '1');
  assert.equal(decode(init.body), '{}');
});

test('byte bodies become Uint8Array views of the same bytes', async () => {
  const bytes = new Uint8Array([0, 1, 2, 3, 4, 5]);
  const fromBuffer = await toMixRequest('https://example.com/', { method: 'POST', body: bytes.buffer });
  assert.deepEqual([...fromBuffer.init.body], [0, 1, 2, 3, 4, 5]);

  const fromView = await toMixRequest('https://example.com/', { method: 'POST', body: new DataView(bytes.buffer, 2, 3) });
  assert.deepEqual([...fromView.init.body], [2, 3, 4]);
});

test('URLSearchParams and Blob bodies are encoded with their content type', async () => {
  const form = await toMixRequest('https://example.com/', { method: 'POST', body: new URLSearchParams({ a: '1', b: 'x y' }) });
  assert.equal(decode(form.init.body), 'a=1&b=x+y');
  assert.equal(form.init.headers['content-type'], 'application/x-www-form-urlencoded;charset=UTF-8');

  const blob = await toMixRequest('https://example.com/', {
    method: 'POST',
    headers: { 'content-type': 'text/custom' },
    body: new Blob(['hi'], { type: 'text/plain' }),
  });
  assert.equal(decode(blob.init.body), 'hi');
  assert.equal(blob.init.headers['content-type'], 'text/custom');
});

test('toResponse keeps repeated headers and drops the body on null-body statuses', async () => {
  const raw = {
    body: new TextEncoder().encode('ok'),
    status: 200,
    statusText: 'OK',
    headers: [['set-cookie', 'a=1'], ['set-cookie', 'b=2'], ['content-type', 'text/plain']],
  };
  const res = toResponse(raw);
  assert.equal(await res.text(), 'ok');
  assert.deepEqual(res.headers.getSetCookie(), ['a=1', 'b=2']);

  for (const status of [204, 205, 304]) {
    const empty = toResponse({ body: new Uint8Array(0), status, statusText: '', headers: [] });
    assert.equal(empty.status, status);
    assert.equal(empty.body, null);
  }
});

test('withSignal rejects with the abort reason and passes results through otherwise', async () => {
  assert.equal(await withSignal(Promise.resolve(1), undefined), 1);
  assert.equal(await withSignal(Promise.resolve(2), new AbortController().signal), 2);

  const before = new AbortController();
  before.abort(new Error('early'));
  await assert.rejects(withSignal(Promise.resolve(3), before.signal), /early/);

  const during = new AbortController();
  const pending = withSignal(new Promise(() => {}), during.signal);
  during.abort(new Error('late'));
  await assert.rejects(pending, /late/);
});

test('withSignal handles a rejection of the abandoned work', async () => {
  let unhandled;
  const onUnhandled = (reason) => {
    unhandled = reason;
  };
  process.on('unhandledRejection', onUnhandled);
  try {
    const aborted = new AbortController();
    aborted.abort(new Error('aborted'));
    await assert.rejects(withSignal(Promise.reject(new Error('network')), aborted.signal), /aborted/);
    await new Promise((resolve) => setTimeout(resolve, 10));
    assert.equal(unhandled, undefined);
  } finally {
    process.off('unhandledRejection', onUnhandled);
  }
});

test('standard methods are upper-cased and other methods keep their case, as in fetch()', async () => {
  assert.equal((await toMixRequest('https://example.com/', { method: 'patch' })).init.method, 'patch');
  assert.equal((await toMixRequest('https://example.com/', { method: 'delete' })).init.method, 'DELETE');
  assert.equal((await toMixRequest('https://example.com/', { method: 'MiXeD' })).init.method, 'MiXeD');
});

test('init.signal wins over the Request signal, and null removes it', () => {
  const initSignal = new AbortController().signal;
  // A Request makes its own signal that follows the one it is given.
  const request = new Request('https://example.com/', { signal: new AbortController().signal });
  assert.equal(pickSignal(request), request.signal);
  assert.equal(pickSignal(request, {}), request.signal);
  assert.equal(pickSignal(request, { signal: initSignal }), initSignal);
  assert.equal(pickSignal(request, { signal: null }), null);
  assert.equal(pickSignal('https://example.com/'), undefined);
});
