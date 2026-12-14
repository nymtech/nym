// @nymproject/mix-fetch
//
// Drop-in `fetch()` replacement that routes HTTP/HTTPS through the Nym mixnet.
// Shares a single mixnet tunnel with @nymproject/mix-dns and
// @nymproject/mix-websocket via @nymproject/mix-tunnel.
//
// v2 surface (clean, no legacy shim):
//
//   import { setupMixTunnel, mixFetch, disconnectMixTunnel } from '@nymproject/mix-fetch';
//   await setupMixTunnel({ preferredIpr, disableCoverTraffic, ... });
//   const res = await mixFetch('https://example.com');
//   await disconnectMixTunnel();
//
// Or, for the "setup + fetch" convenience:
//
//   const mixFetch = await createMixFetch({ ...opts });
//   const res = await mixFetch('https://example.com');
//
// See `SetupMixTunnelOpts` (re-exported from @nymproject/mix-tunnel) for the
// full options surface, which mirrors smolmix-wasm's SetupOpts.

import {
  getMixTunnel,
  setupMixTunnel,
  disconnectMixTunnel,
  getTunnelState,
  SetupMixTunnelOpts,
} from '@nymproject/mix-tunnel';
import { MixFetchInput, pickSignal, toMixRequest, toResponse, withSignal } from './request.js';

export { setupMixTunnel, disconnectMixTunnel, getTunnelState };
export type { SetupMixTunnelOpts, MixFetchInput };

/**
 * Fetch over the mixnet. Takes the same arguments as `fetch()` and returns a `Response`.
 *
 * Requires the tunnel to be up: call `setupMixTunnel(opts)` first, or use
 * `createMixFetch(opts)` to combine setup + fetch.
 *
 * Only `method`, `headers`, `body` and `redirect` reach the network. An abort `signal`
 * rejects the returned promise. If it aborts before the request is sent, the request is
 * not sent; after that, the request inside the tunnel still runs to completion.
 * `Accept-Encoding` is always `identity`, whatever the caller sets.
 */
export const mixFetch = async (input: MixFetchInput, init?: RequestInit): Promise<Response> => {
  const signal = pickSignal(input, init);
  signal?.throwIfAborted();
  // The signal also covers the preparation: reading a Request body and waiting for the tunnel.
  const send = async () => {
    const request = await toMixRequest(input, init);
    const tunnel = await getMixTunnel();
    // An abort during the awaits above has already rejected the call; do not send the request.
    signal?.throwIfAborted();
    return toResponse(await tunnel.mixFetch(request.url, request.init));
  };
  return withSignal(send(), signal);
};

/** The parts of an ethers v6 `FetchRequest` that `mixGetUrl` reads. */
export interface EthersFetchRequest {
  url: string;
  method: string;
  headers: Record<string, string>;
  body: null | Uint8Array;
  timeout: number;
  /** Set when the request has `Authorization` credentials. */
  credentials?: null | string;
  /** Allows `credentials` over plain HTTP. */
  allowInsecureAuthentication?: boolean;
}

/** The parts of an ethers v6 `FetchCancelSignal` that `mixGetUrl` reads. */
export interface EthersCancelSignal {
  readonly cancelled: boolean;
  addListener(listener: () => void): void;
}

/** The ethers v6 `GetUrlResponse` shape. */
export interface EthersGetUrlResponse {
  statusCode: number;
  statusMessage: string;
  headers: Record<string, string>;
  body: null | Uint8Array;
}

/**
 * An ethers v6 `getUrlFunc` that sends the request through the mixnet. Applies the
 * request's `timeout` and ethers' cancel signal, and refuses credentials set with
 * `setCredentials()` over plain HTTP unless `allowInsecureAuthentication` is set, as
 * ethers' own transport does. An `Authorization` header set with `setHeader()` is not
 * checked and is sent over plain HTTP. Redirects
 * are followed inside the tunnel: ethers makes a new request for a redirect, and that
 * request does not keep a `getUrlFunc` set on the first one. ethers itself handles retries and throttling.
 * The types are structural, so this package does not depend on ethers.
 *
 * Requires the tunnel to be up: call {@link setupMixTunnel} first.
 *
 * ```ts
 * await setupMixTunnel();
 * const request = new FetchRequest('https://bsc-dataseed.bnbchain.org');
 * request.getUrlFunc = mixGetUrl;
 * const provider = new JsonRpcProvider(request, 56, { staticNetwork: true });
 * ```
 *
 * Or, for every ethers request in the process: `FetchRequest.registerGetUrl(mixGetUrl)`.
 */
export const mixGetUrl = async (
  req: EthersFetchRequest,
  cancel?: EthersCancelSignal,
): Promise<EthersGetUrlResponse> => {
  // ethers' own getUrl rejects with these `code` values, which `isError(e, code)` reads.
  const ethersError = (message: string, code: 'CANCELLED' | 'TIMEOUT' | 'UNSUPPORTED_OPERATION') =>
    Object.assign(new Error(message), { code });
  if (cancel?.cancelled) throw ethersError('request cancelled', 'CANCELLED');
  // Between the exit and the server, plain HTTP is readable, so keep ethers' guard.
  const protocol = req.url.split(':')[0].toLowerCase();
  if (protocol !== 'https' && req.credentials && !req.allowInsecureAuthentication) {
    throw ethersError('insecure authorized connections unsupported', 'UNSUPPORTED_OPERATION');
  }
  const abort = new AbortController();
  cancel?.addListener(() => abort.abort(ethersError('request cancelled', 'CANCELLED')));
  const timer = setTimeout(
    () => abort.abort(ethersError(`request timed out after ${req.timeout} ms`, 'TIMEOUT')),
    req.timeout,
  );
  try {
    const res = await mixFetch(req.url, {
      method: req.method,
      headers: req.headers,
      body: req.body ?? undefined,
      signal: abort.signal,
    });
    // Headers.forEach yields each Set-Cookie value separately; join them as ethers does.
    const headers: Record<string, string> = {};
    res.headers.forEach((value, name) => {
      headers[name] = headers[name] === undefined ? value : `${headers[name]}, ${value}`;
    });
    return {
      statusCode: res.status,
      statusMessage: res.statusText,
      headers,
      body: new Uint8Array(await res.arrayBuffer()),
    };
  } finally {
    clearTimeout(timer);
  }
};

/**
 * Convenience: set up the tunnel and return a fetch-bound function. Equivalent
 * to `await setupMixTunnel(opts); return mixFetch;`. Safe to call multiple
 * times; the underlying tunnel is a singleton.
 */
export const createMixFetch = async (opts?: SetupMixTunnelOpts): Promise<typeof mixFetch> => {
  await setupMixTunnel(opts);
  return mixFetch;
};
