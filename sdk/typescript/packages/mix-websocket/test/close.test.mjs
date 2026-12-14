// Unit check of the close-event parsing: smolmix-wasm sends close info as "<code> <reason>".
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { closeInit, closeEvent } from '../dist/close.js';

test('closeInit parses every format the wasm sends', () => {
  assert.deepEqual(closeInit('1000 '), { code: 1000, reason: '', wasClean: true });
  assert.deepEqual(closeInit('1005'), { code: 1005, reason: '', wasClean: true });
  assert.deepEqual(closeInit('1006 connection lost'), { code: 1006, reason: 'connection lost', wasClean: false });
  assert.deepEqual(closeInit('4001 multi\nline'), { code: 4001, reason: 'multi\nline', wasClean: true });
  assert.deepEqual(closeInit(undefined), {});
  assert.deepEqual(closeInit('no code'), {});
});

test('closeEvent carries code, reason and wasClean with and without a global CloseEvent', () => {
  const withGlobal = closeEvent('1000 ');
  assert.equal(withGlobal.code, 1000);
  assert.equal(withGlobal.reason, '');
  assert.equal(withGlobal.wasClean, true);

  const saved = globalThis.CloseEvent;
  delete globalThis.CloseEvent;
  try {
    const fallback = closeEvent('1006 connection lost');
    assert.equal(fallback.type, 'close');
    assert.equal(fallback.code, 1006);
    assert.equal(fallback.reason, 'connection lost');
    assert.equal(fallback.wasClean, false);
  } finally {
    if (saved) globalThis.CloseEvent = saved;
  }
});
