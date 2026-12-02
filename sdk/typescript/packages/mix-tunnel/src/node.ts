/// <reference types="node" />
// Node.js entry point (Node 22 or later). Node provides every host API smolmix-wasm
// needs except IndexedDB, so this entry loads the wasm on the calling thread and
// adds an in-memory IndexedDB instead of running a Web Worker.

// ponytail: in-memory storage, so each process gets a new client identity and gateway registration. Add a file-backed IndexedDB if cold start matters.
import 'fake-indexeddb/auto';
import { readFile } from 'node:fs/promises';
import init, { main } from '@nymproject/smolmix-wasm';
import { createTunnelApi } from './api';
import type { IMixTunnelWorker, SetupMixTunnelOpts, TunnelState } from './types';

export * from './types';

let tunnelPromise: Promise<IMixTunnelWorker> | undefined;

const createTunnel = async (): Promise<IMixTunnelWorker> => {
  const bytes = await readFile(new URL('./smolmix_wasm_bg.wasm', import.meta.url));
  await init({ module_or_path: bytes });
  main();
  return createTunnelApi();
};

/** Get the singleton tunnel handle. The first call loads smolmix-wasm. */
export const getMixTunnel = async (): Promise<IMixTunnelWorker> => {
  if (!tunnelPromise) {
    tunnelPromise = createTunnel();
  }
  return tunnelPromise;
};

/** Initialise the mixnet tunnel. Idempotent; safe to call from multiple feature packages. */
export const setupMixTunnel = async (opts?: SetupMixTunnelOpts): Promise<void> => {
  const tunnel = await getMixTunnel();
  await tunnel.setupMixTunnel(opts);
};

/**
 * Tear the tunnel down. After this, the wasm is unusable until the process restarts.
 *
 * The process does not exit by itself afterwards: wasmtimer never clears the JS timeouts it
 * schedules, so timers of up to about 3 hours stay pending. Call `process.exit()` when done.
 */
export const disconnectMixTunnel = async (): Promise<void> => {
  if (!tunnelPromise) return;
  const tunnel = await tunnelPromise;
  await tunnel.disconnectMixTunnel();
};

/** Inspect the current tunnel state. Pre-setup reads as `connecting`. */
export const getTunnelState = async (): Promise<TunnelState> => {
  const tunnel = await getMixTunnel();
  return tunnel.getTunnelState();
};

/** No worker boundary in Node, so callbacks pass through as they are. Kept for API parity with the browser entry. */
export const proxy = <T>(value: T): T => value;
