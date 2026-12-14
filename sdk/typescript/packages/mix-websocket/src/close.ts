// smolmix-wasm sends close info as "<code> <reason>", for example "1000 " or "1006 connection lost".
// 1006 is the only code it sends without a close handshake.
export function closeInit(data: unknown): CloseEventInit {
  const match = typeof data === 'string' ? /^(\d+) ?(.*)$/s.exec(data) : null;
  if (!match) return {};
  const code = Number(match[1]);
  return { code, reason: match[2], wasClean: code !== 1006 };
}

// Node 22 has no global CloseEvent. mix-tunnel's Node entry adds one, so this fallback
// to a plain Event with the same fields is only a safeguard.
export function closeEvent(data: unknown): Event {
  const init = closeInit(data);
  if (typeof CloseEvent === 'function') return new CloseEvent('close', init);
  return Object.assign(new Event('close'), {
    code: init.code ?? 0,
    reason: init.reason ?? '',
    wasClean: init.wasClean ?? false,
  });
}
