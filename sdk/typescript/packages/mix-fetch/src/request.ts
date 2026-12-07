// Converts fetch() arguments into the plain init object that smolmix-wasm reads, and the
// wasm's plain response object back into a Response.
//
// smolmix-wasm reads `method`, `headers` (own keys of a plain object), `body` (string,
// Uint8Array or ArrayBuffer) and `redirect`, and nothing else. In the browser the init
// also crosses a postMessage boundary, so an AbortSignal or any other non-cloneable
// value in it makes the call throw a DataCloneError.

import type { MixFetchResponseInit } from '@nymproject/mix-tunnel';

export type MixFetchInput = string | URL | Request;

export interface MixFetchRequest {
  url: string;
  init: {
    method: string;
    headers: Record<string, string>;
    body?: string | Uint8Array;
    redirect?: RequestRedirect;
  };
}

// Duck-typed rather than `instanceof Request`, so that a Request from another realm or
// from the undici package also works.
export const isRequest = (input: unknown): input is Request =>
  typeof input === 'object' &&
  input !== null &&
  typeof (input as Request).url === 'string' &&
  typeof (input as Request).method === 'string';

const toPlainHeaders = (headers: HeadersInit | undefined): Record<string, string> => {
  const plain: Record<string, string> = {};
  new Headers(headers).forEach((value, name) => {
    plain[name] = value;
  });
  return plain;
};

// Body types that the wasm cannot read (URLSearchParams, Blob, FormData, streams) go
// through Response, which also gives the content type that fetch() would send for them.
const toBody = async (
  body: BodyInit | null | undefined,
): Promise<{ bytes?: string | Uint8Array; contentType?: string }> => {
  if (body === null || body === undefined) return {};
  if (typeof body === 'string') return { bytes: body, contentType: 'text/plain;charset=UTF-8' };
  if (body instanceof ArrayBuffer) return { bytes: new Uint8Array(body) };
  if (ArrayBuffer.isView(body)) return { bytes: new Uint8Array(body.buffer, body.byteOffset, body.byteLength) };

  const encoded = new Response(body);
  return {
    bytes: new Uint8Array(await encoded.arrayBuffer()),
    contentType: encoded.headers.get('content-type') ?? undefined,
  };
};

// fetch() upper-cases only these methods. Other method names are case-sensitive.
const NORMALISED_METHODS = new Set(['DELETE', 'GET', 'HEAD', 'OPTIONS', 'POST', 'PUT']);
const normaliseMethod = (method: string): string =>
  NORMALISED_METHODS.has(method.toUpperCase()) ? method.toUpperCase() : method;

/**
 * The signal that applies to a fetch() call. As in fetch(), `init.signal` wins over the
 * Request's signal, and an explicit `null` removes the Request's signal.
 */
export const pickSignal = (input: MixFetchInput, init?: RequestInit): AbortSignal | null | undefined => {
  if (init?.signal !== undefined) return init.signal;
  return isRequest(input) ? input.signal : undefined;
};

/** Normalise the arguments of a fetch() call into the shape that smolmix-wasm reads. */
export const toMixRequest = async (input: MixFetchInput, init?: RequestInit): Promise<MixFetchRequest> => {
  const request = isRequest(input) ? input : undefined;
  const url = request ? request.url : String(input);
  const method = normaliseMethod(init?.method ?? request?.method ?? 'GET');
  const headers = toPlainHeaders(init?.headers ?? request?.headers);

  // As in fetch(), a null or missing `init.body` keeps the Request's body.
  let body: BodyInit | null | undefined = init?.body;
  if (body == null && request?.body) body = await request.arrayBuffer();
  if (body != null && (method === 'GET' || method === 'HEAD')) {
    throw new TypeError(`a ${method} request cannot have a body`);
  }

  const { bytes, contentType } = await toBody(body);
  if (contentType && headers['content-type'] === undefined) headers['content-type'] = contentType;

  const redirect = init?.redirect ?? request?.redirect;
  return {
    url,
    init: {
      method,
      headers,
      body: bytes,
      ...(redirect ? { redirect } : {}),
    },
  };
};

// The Fetch standard does not allow a body on these statuses; the Response
// constructor throws if one is given, even an empty one.
const NULL_BODY_STATUSES = new Set([204, 205, 304]);

/** Build a Response from the plain object that smolmix-wasm returns. */
export const toResponse = (raw: MixFetchResponseInit): Response =>
  // `raw.body` is typed `Uint8Array<ArrayBufferLike>`, which BodyInit does not accept
  // because of SharedArrayBuffer. The wasm always returns a non-shared array.
  new Response(NULL_BODY_STATUSES.has(raw.status) ? null : (raw.body as BodyInit), {
    status: raw.status,
    statusText: raw.statusText,
    headers: new Headers(raw.headers),
  });

/**
 * Reject with the signal's reason when it aborts. The request inside the tunnel is not
 * cancelled: it runs to completion and its result is discarded.
 */
export const withSignal = <T>(work: Promise<T>, signal: AbortSignal | null | undefined): Promise<T> => {
  if (!signal) return work;
  // Handle `work` before anything else, so that its rejection after an abort is not
  // an unhandled rejection.
  return new Promise<T>((resolve, reject) => {
    const onAbort = () => reject(signal.reason);
    work.then(resolve, reject).finally(() => signal.removeEventListener('abort', onAbort));
    if (signal.aborted) onAbort();
    else signal.addEventListener('abort', onAbort, { once: true });
  });
};
