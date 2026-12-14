// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! TCP/TLS connection construction shared by `mixFetch` and `mixWebSocket`,
//! plus (under the `fetch` feature) the HTTP orchestration + JS `RequestInit` shim.

use std::net::SocketAddr;
use std::time::Duration;

use crate::dns;
use crate::error::FetchError;
use crate::stream::PooledConn;
use crate::tls;
use crate::tunnel::WasmTunnel;

// HTTP-orchestration imports: only needed when the `fetch` feature is on.
#[cfg(feature = "fetch")]
use crate::http::{self, HttpResponse};
#[cfg(feature = "fetch")]
use js_sys::{Array, Object, Reflect, Uint8Array};
#[cfg(feature = "fetch")]
use url::Url;
#[cfg(feature = "fetch")]
use wasm_bindgen::JsCast;
#[cfg(feature = "fetch")]
use wasm_bindgen::JsValue;

/// Options extracted from a JS `RequestInit` object.
#[cfg(feature = "fetch")]
struct FetchInit {
    method: String,
    headers: Vec<(String, String)>,
    body: Option<Vec<u8>>,
    redirect: RedirectMode,
}

/// `RequestInit.redirect`. `manual` returns the redirect response itself,
/// where a browser's fetch returns an opaque-redirect response.
#[cfg(feature = "fetch")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RedirectMode {
    /// Follow up to `max_redirects` hops (the default).
    Follow,
    /// Fail the request at the first redirect.
    Error,
    /// Return the redirect response itself to the caller.
    Manual,
}

#[cfg(feature = "fetch")]
impl RedirectMode {
    /// Read `init.redirect`. Only an absent value defaults to `follow`.
    fn from_init(init: &JsValue) -> Result<Self, FetchError> {
        let value = Reflect::get(init, &JsValue::from_str("redirect"))
            .map_err(|e| FetchError::Js(format!("failed to read 'redirect': {e:?}")))?;
        if value.is_undefined() {
            return Ok(Self::Follow);
        }
        match value.as_string() {
            Some(mode) => Self::parse(&mode),
            None => Err(FetchError::Http(
                "invalid redirect mode (expected follow, error or manual)".into(),
            )),
        }
    }

    fn parse(value: &str) -> Result<Self, FetchError> {
        match value {
            "follow" => Ok(Self::Follow),
            "error" => Ok(Self::Error),
            "manual" => Ok(Self::Manual),
            other => Err(FetchError::Http(format!(
                "invalid redirect mode '{other}' (expected follow, error or manual)"
            ))),
        }
    }
}

/// Execute a fetch request through the mixnet tunnel.
#[cfg(feature = "fetch")]
pub async fn fetch(
    tunnel: &WasmTunnel,
    url_str: &str,
    init: &JsValue,
) -> Result<JsValue, FetchError> {
    let mut opts = parse_init(init)?;
    let mut url = Url::parse(url_str)?;
    if !is_http_scheme(&url) {
        return Err(FetchError::Http(format!(
            "unsupported scheme '{}' (expected http or https)",
            url.scheme()
        )));
    }
    let mut method = opts.method.clone();
    let mut body = opts.body.clone();
    let max_redirects = tunnel.max_redirects();

    for redirect_count in 0..=max_redirects {
        let host = url
            .host_str()
            .ok_or_else(|| FetchError::Http("URL has no host".into()))?
            .to_string();
        let port = url
            .port_or_known_default()
            .ok_or_else(|| FetchError::Http("URL has no port and scheme is unknown".into()))?;
        let is_https = url.scheme() == "https";

        if redirect_count == 0 {
            crate::util::debug_log!("[fetch] {} {} ({})", method, url.as_str(), url.scheme());
        } else {
            crate::util::debug_log!(
                "[fetch] redirect #{redirect_count} → {host}:{port} ({})",
                url.scheme()
            );
        }

        // Per-origin lock: serialise TCP+TLS handshake, release before HTTP.
        let (conn, from_pool) = {
            let origin_lock = tunnel.origin_lock(&host, port);
            crate::util::debug_log!("[fetch] acquiring origin lock for {host}:{port}...");
            let _guard = origin_lock.lock().await;
            crate::util::debug_log!("[fetch] origin lock ACQUIRED for {host}:{port}");

            let result = match tunnel.take_pooled(&host, port) {
                Some(c) => {
                    crate::util::debug_log!("[fetch] pool HIT for {host}:{port}");
                    (c, true)
                }
                None => {
                    crate::util::debug_log!("[fetch] pool MISS for {host}:{port}, new connection");
                    (new_connection(tunnel, &host, port, is_https).await?, false)
                }
            };

            crate::util::debug_log!("[fetch] origin lock RELEASED for {host}:{port}");
            result
        };

        // Retry idempotent methods once on a fresh connection in two situations:
        //   1. The connection came from the pool and failed for any reason
        //      (typical: server already half-closed the keep-alive socket).
        //   2. A fresh connection received the response headers but hyper saw
        //      the body truncate before `Content-Length` / chunked terminator.
        //      Cloudflare-fronted hosts do this transiently under load — the
        //      next attempt usually completes cleanly.
        //
        // We only retry idempotent methods because hyper can fail mid-body-write
        // and we have no reliable way to tell whether the server already received
        // and acted on the request. A silent retry of POST/PUT/PATCH/DELETE could
        // duplicate side-effects (double payment, repeat resource creation, etc.).
        let http_result =
            http::request(conn, &method, &url, &opts.headers, body.as_deref(), None).await;

        let should_retry_fresh = |err: &FetchError| -> bool {
            if !is_idempotent(&method) {
                return false;
            }
            if from_pool {
                // Any pooled failure is retryable.
                return true;
            }
            // Fresh-conn case: only retry on hyper's incomplete-message,
            // i.e. genuine mid-body truncation, not handshake / TLS / IO errors.
            matches!(err, FetchError::Hyper(e) if e.is_incomplete_message())
        };

        let (response, reusable, conn) = match http_result {
            Ok(result) => result,
            Err(first_err) if should_retry_fresh(&first_err) => {
                let reason = if from_pool {
                    "pooled connection failed"
                } else {
                    "body truncated mid-stream"
                };
                crate::util::debug_log!(
                    "[fetch] {reason} ({first_err}), retrying with fresh connection"
                );
                let fresh = new_connection(tunnel, &host, port, is_https).await?;
                match http::request(fresh, &method, &url, &opts.headers, body.as_deref(), None)
                    .await
                {
                    Ok(result) => result,
                    Err(e) => {
                        crate::util::debug_error!(
                            "[fetch] fresh connection also failed: {e} (first attempt: {first_err})"
                        );
                        return Err(e);
                    }
                }
            }
            Err(e) => return Err(e),
        };

        crate::util::debug_log!(
            "[fetch] {} {} ({} bytes, reusable={})",
            response.status,
            response.status_text,
            response.body.len(),
            reusable
        );

        // 3. Return connection to pool if reusable
        if reusable {
            crate::util::debug_log!("[fetch] returning connection to pool for {host}:{port}");
            tunnel.return_to_pool(host, port, conn);
        }

        // 4. Only `follow` goes on to a redirect. Under `error` a redirect
        //    status fails before `Location` is read, as in the Fetch
        //    standard; every other response returns as it is.
        match opts.redirect {
            RedirectMode::Follow => {}
            RedirectMode::Error if is_redirect_status(response.status) => {
                return Err(FetchError::Http(format!(
                    "{} redirect refused: redirect mode is 'error'",
                    response.status
                )));
            }
            RedirectMode::Error | RedirectMode::Manual => return serialise_response(&response),
        }

        // 5. Follow redirects (3xx with Location header). Any other status,
        //    or a 3xx without Location, returns directly.
        if !(300..400).contains(&response.status) {
            return serialise_response(&response);
        }

        let location = response
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("location"))
            .map(|(_, v)| v.clone());

        let Some(location) = location else {
            return serialise_response(&response);
        };

        crate::util::debug_log!("[fetch] {} → Location: {location}", response.status);

        let prev_url = url.clone();
        url = prev_url
            .join(&location)
            .map_err(|e| FetchError::Http(format!("invalid redirect URL '{location}': {e}")))?;

        // Reject non-HTTP schemes (javascript:, file:, data:, …) and any
        // HTTPS to HTTP downgrade; classic redirect exfiltration shapes.
        if !is_http_scheme(&url) {
            return Err(FetchError::Http(format!(
                "redirect to unsupported scheme '{}' rejected",
                url.scheme()
            )));
        }
        if prev_url.scheme() == "https" && url.scheme() == "http" {
            return Err(FetchError::Http(
                "redirect from https to http rejected (would leak credentials)".into(),
            ));
        }

        // Strip credential-bearing headers on cross-origin redirects so
        // Authorization / Cookie / Proxy-Authorization never follow a hop
        // to a different origin. Same-origin redirects keep them.
        if prev_url.origin() != url.origin() {
            strip_sensitive_headers(&mut opts.headers);
        }

        // As in the Fetch standard: a 301 or 302 after a POST, and a 303 after any method
        // but GET or HEAD, becomes a GET without a body. The body headers go too, because a
        // stale Content-Length makes the server wait for bytes that never come.
        // 307/308 and the other cases keep the method and the body.
        if redirect_changes_to_get(response.status, &method) {
            method = "GET".into();
            body = None;
            strip_body_headers(&mut opts.headers);
        }
    }

    Err(FetchError::Http(format!(
        "too many redirects (>{max_redirects})"
    )))
}

/// Connect + TLS-handshake attempts on fresh sockets before giving up.
const CONNECT_ATTEMPTS: u32 = 3;

/// Base delay between connect retries, multiplied by the attempt number for a
/// mild linear backoff (50ms before the 2nd attempt, 100ms before the 3rd).
///
/// Kept small on purpose: the transient failure here is a lost handshake
/// segment, not congestion that needs time to clear.
/// The backoff only avoids re-launching a fresh socket the instant
/// the previous one reset.
const CONNECT_BACKOFF_MS: u64 = 50;

/// Deadline for one connect attempt (TCP connect plus TLS handshake). Neither
/// step has a timeout of its own, and a handshake whose server flight is lost
/// can stall for over a minute before the server closes it, while a retry on a
/// fresh socket usually completes in seconds. A cold handshake through the
/// mixnet takes up to about 10 s on a slow client.
const CONNECT_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(20);

/// Create a fresh connection: DNS resolve → TCP connect → optional TLS, with
/// retry on transient failure.
///
/// The mixnet reorders and drops packets, so a single multi-segment handshake
/// flight (the server's certificate) can stall on a lost segment and the
/// connection resets with a handshake EOF. A fresh socket (new ephemeral port,
/// new sphinx packets) usually dodges the specific loss. Connect + handshake
/// send no application data, so retrying them carries no idempotency risk for
/// any HTTP method.
pub(crate) async fn new_connection(
    tunnel: &WasmTunnel,
    host: &str,
    port: u16,
    is_https: bool,
) -> Result<PooledConn, FetchError> {
    // Resolve once: a DNS failure is not transient the way a lost handshake
    // segment is, and re-resolving per attempt would just repeat the lookup.
    let ip = dns::resolve(tunnel, host).await?;
    let addr = SocketAddr::new(ip, port);
    connect_resolved(tunnel, addr, host, is_https).await
}

/// Connect to an already-resolved address, with the fresh-socket retry loop.
/// Split out of `new_connection` so the DoH path, whose endpoint is an IP
/// literal, connects without recursing back into `dns::resolve`; that recursion
/// (resolve -> doh_query -> new_connection -> resolve) makes the async call
/// graph infinitely sized.
async fn connect_resolved(
    tunnel: &WasmTunnel,
    addr: SocketAddr,
    host: &str,
    is_https: bool,
) -> Result<PooledConn, FetchError> {
    let mut last_err = None;
    for attempt in 1..=CONNECT_ATTEMPTS {
        let attempt_result = wasmtimer::tokio::timeout(
            CONNECT_ATTEMPT_TIMEOUT,
            connect_once(tunnel, addr, host, is_https),
        )
        .await
        .unwrap_or_else(|_| {
            Err(FetchError::Io(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "connect attempt timed out",
            )))
        });
        match attempt_result {
            Ok(conn) => return Ok(conn),
            // Only connect / handshake I/O errors are transient over the
            // mixnet. A bad TLS server name or other non-I/O error fails
            // identically on retry, so propagate it immediately.
            Err(e @ FetchError::Io(_)) => {
                if attempt < CONNECT_ATTEMPTS {
                    crate::util::debug_log!(
                        "[fetch] connect attempt {attempt}/{CONNECT_ATTEMPTS} to '{host}' failed ({e}), retrying with fresh connection"
                    );
                    wasmtimer::tokio::sleep(Duration::from_millis(
                        attempt as u64 * CONNECT_BACKOFF_MS,
                    ))
                    .await;
                } else {
                    crate::util::debug_error!(
                        "[fetch] connect to '{host}' failed after {CONNECT_ATTEMPTS} attempts: {e}"
                    );
                }
                last_err = Some(e);
            }
            Err(e) => return Err(e),
        }
    }
    Err(last_err.unwrap_or_else(|| FetchError::Http("connect attempts exhausted".into())))
}

/// Ceiling on a DoH response body. A DNS message is length-prefixed by two bytes,
/// so it can never exceed 65535 bytes, and an `application/dns-message` DoH body is
/// exactly that message. 64 KiB covers that ceiling: a legitimate answer is always
/// under it, while a misbehaving or hostile resolver cannot balloon WASM memory.
#[cfg(feature = "fetch")]
pub(crate) const MAX_DOH_RESPONSE_BYTES: usize = 64 * 1024;

/// Send one DoH query (RFC 8484) and return the HTTP response, so the DNS layer
/// can read both the status (rate-limit visibility) and the wire-format body.
///
/// Uses the GET form: base64url (no padding) of the wire query in `?dns=`. GET is
/// idempotent, so a pooled connection the resolver half-closed is retried once on
/// a fresh socket, and a warm connection is safe to reuse (only the first lookup
/// pays the cold TLS handshake). `dns::resolve` already serialises all DNS, so no
/// per-origin lock is taken here. TLS to an IP-literal endpoint (e.g. 1.1.1.1)
/// works because `ServerName::try_from` yields an `IpAddress` and rustls verifies
/// against the certificate's IP SAN.
#[cfg(feature = "fetch")]
pub(crate) async fn doh_query(
    tunnel: &WasmTunnel,
    endpoint: &Url,
    query_wire: &[u8],
    timeout: Duration,
) -> Result<HttpResponse, FetchError> {
    use base64::Engine as _;

    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(query_wire);
    let query = format!("dns={encoded}");
    let mut url = endpoint.clone();
    url.set_query(Some(query.as_str()));

    let host = url
        .host_str()
        .ok_or_else(|| FetchError::Dns("DoH endpoint has no host".into()))?
        .to_string();
    // DoH endpoints must be IP-literal: the resolver is dialled directly, without
    // a DNS lookup, so name resolution never recurses back into the resolver that
    // is mid-lookup. The defaults are IP literals; this rejects a misconfigured
    // custom hostname endpoint with a clear error instead of a silent stall.
    let ip: std::net::IpAddr = host.parse().map_err(|_| {
        FetchError::Dns(format!(
            "DoH endpoint {endpoint} must use an IP-literal host, not a hostname"
        ))
    })?;
    let port = url.port_or_known_default().unwrap_or(443);
    let addr = std::net::SocketAddr::new(ip, port);
    let headers = [("Accept".to_string(), "application/dns-message".to_string())];

    let fut = async move {
        // A pooled DoH connection is always HTTP/1.1: HTTP/2 connections are
        // never pooled, so a pool hit uses the HTTP/1.1 request path directly.
        // The pool keys on (host, port) with no scheme; DoH is always HTTPS, so a
        // pooled plaintext connection here would skip TLS. Reuse only a TLS
        // connection; drop anything else and connect fresh.
        if let Some(conn @ PooledConn::Tls(_)) = tunnel.take_pooled(&host, port) {
            match http::request(
                conn,
                "GET",
                &url,
                &headers,
                None,
                Some(MAX_DOH_RESPONSE_BYTES),
            )
            .await
            {
                Ok((response, reusable, conn)) => {
                    if reusable {
                        tunnel.return_to_pool(host.clone(), port, conn);
                    }
                    return Ok(response);
                }
                Err(e) => {
                    crate::util::debug_log!(
                        "[dns] pooled DoH connection to {host} failed ({e}); retrying fresh"
                    );
                    // fall through to a fresh connection
                }
            }
        }

        let (response, poolable) = doh_fresh(tunnel, addr, &host, &url, &headers).await?;
        if let Some(conn) = poolable {
            tunnel.return_to_pool(host, port, conn);
        }
        Ok(response)
    };

    wasmtimer::tokio::timeout(timeout, fut)
        .await
        .map_err(|_| FetchError::Timeout)?
}

/// Fresh DoH connect and send, dispatching on the negotiated protocol. Returns
/// the response and, when the connection is reusable, the connection to pool.
/// HTTP/2 connections are single-request and never poolable, so they return
/// `None`.
#[cfg(feature = "fetch")]
async fn doh_fresh(
    tunnel: &WasmTunnel,
    addr: SocketAddr,
    host: &str,
    url: &Url,
    headers: &[(String, String)],
) -> Result<(HttpResponse, Option<PooledConn>), FetchError> {
    let (conn, is_h2) = connect_doh(tunnel, addr, host).await?;
    if is_h2 {
        let response =
            http::request_h2(conn, "GET", url, headers, Some(MAX_DOH_RESPONSE_BYTES)).await?;
        return Ok((response, None));
    }
    let (response, reusable, conn) = http::request(
        conn,
        "GET",
        url,
        headers,
        None,
        Some(MAX_DOH_RESPONSE_BYTES),
    )
    .await?;
    Ok((response, reusable.then_some(conn)))
}

/// DoH connect with the same fresh-socket retry loop as `connect_resolved`, but
/// using the DoH TLS config (ALPN `h2` then `http/1.1`) and reporting which the
/// resolver selected. Kept separate so the general fetch connect path is
/// untouched.
#[cfg(feature = "fetch")]
async fn connect_doh(
    tunnel: &WasmTunnel,
    addr: SocketAddr,
    host: &str,
) -> Result<(PooledConn, bool), FetchError> {
    let mut last_err = None;
    for attempt in 1..=CONNECT_ATTEMPTS {
        match connect_doh_once(tunnel, addr, host).await {
            Ok(pair) => return Ok(pair),
            Err(e @ FetchError::Io(_)) => {
                if attempt < CONNECT_ATTEMPTS {
                    crate::util::debug_log!(
                        "[dns] DoH connect attempt {attempt}/{CONNECT_ATTEMPTS} to '{host}' failed ({e}), retrying fresh"
                    );
                    wasmtimer::tokio::sleep(Duration::from_millis(
                        attempt as u64 * CONNECT_BACKOFF_MS,
                    ))
                    .await;
                } else {
                    crate::util::debug_error!(
                        "[dns] DoH connect to '{host}' failed after {CONNECT_ATTEMPTS} attempts: {e}"
                    );
                }
                last_err = Some(e);
            }
            Err(e) => return Err(e),
        }
    }
    Err(last_err.unwrap_or_else(|| FetchError::Http("connect attempts exhausted".into())))
}

/// One DoH TCP connect + TLS handshake, returning the negotiated-HTTP/2 flag.
#[cfg(feature = "fetch")]
async fn connect_doh_once(
    tunnel: &WasmTunnel,
    addr: SocketAddr,
    host: &str,
) -> Result<(PooledConn, bool), FetchError> {
    crate::util::debug_log!("[dns] DoH TCP connecting to {addr}...");
    let tcp = tunnel.tcp_connect(addr).await.map_err(FetchError::Io)?;
    crate::util::debug_log!("[dns] DoH TCP connected to {addr}");
    let (tls_stream, is_h2) = tls::connect_doh(tcp, host).await?;
    Ok((PooledConn::Tls(tls_stream), is_h2))
}

/// One connect + optional TLS handshake on a fresh socket.
async fn connect_once(
    tunnel: &WasmTunnel,
    addr: SocketAddr,
    host: &str,
    is_https: bool,
) -> Result<PooledConn, FetchError> {
    crate::util::debug_log!("[fetch] TCP connecting to {addr}...");
    let tcp = tunnel.tcp_connect(addr).await.map_err(FetchError::Io)?;
    crate::util::debug_log!("[fetch] TCP connected to {addr}");

    if is_https {
        crate::util::debug_log!("[fetch] TLS handshake with '{host}'...");
        let tls_stream = tls::connect(tcp, host).await?;
        crate::util::debug_log!("[fetch] TLS handshake complete with '{host}'");
        Ok(PooledConn::Tls(tls_stream))
    } else {
        Ok(PooledConn::Plain(tcp))
    }
}

// RequestInit extraction (via js_sys::Reflect, no serde): `fetch` feature only.

/// Extract method, headers, body, and redirect mode from a JS `RequestInit` object.
#[cfg(feature = "fetch")]
fn parse_init(init: &JsValue) -> Result<FetchInit, FetchError> {
    // Handle undefined/null init (bare GET request)
    if init.is_undefined() || init.is_null() {
        return Ok(FetchInit {
            method: "GET".into(),
            headers: Vec::new(),
            body: None,
            redirect: RedirectMode::Follow,
        });
    }

    let method = Reflect::get(init, &JsValue::from_str("method"))
        .ok()
        .and_then(|v| v.as_string())
        .unwrap_or_else(|| "GET".into());

    let headers = extract_headers(init)?;
    let body = extract_body(init)?;
    let redirect = RedirectMode::from_init(init)?;

    Ok(FetchInit {
        method,
        headers,
        body,
        redirect,
    })
}

/// Extract headers from a plain JS object `{ "Header-Name": "value" }`.
#[cfg(feature = "fetch")]
fn extract_headers(init: &JsValue) -> Result<Vec<(String, String)>, FetchError> {
    let headers_val = match Reflect::get(init, &JsValue::from_str("headers")) {
        Ok(v) if !v.is_undefined() && !v.is_null() => v,
        _ => return Ok(Vec::new()),
    };

    let mut result = Vec::new();

    if let Some(obj) = headers_val.dyn_ref::<Object>() {
        let keys = Object::keys(obj);
        for i in 0..keys.length() {
            let key_val = keys.get(i);
            if let Some(key) = key_val.as_string() {
                if let Ok(val) = Reflect::get(obj, &key_val) {
                    if let Some(val_str) = val.as_string() {
                        result.push((key, val_str));
                    }
                }
            }
        }
    }

    Ok(result)
}

/// Extract the request body. Supports string, Uint8Array, and ArrayBuffer.
#[cfg(feature = "fetch")]
fn extract_body(init: &JsValue) -> Result<Option<Vec<u8>>, FetchError> {
    let body_val = match Reflect::get(init, &JsValue::from_str("body")) {
        Ok(v) if !v.is_undefined() && !v.is_null() => v,
        _ => return Ok(None),
    };

    // String body → UTF-8 bytes
    if let Some(s) = body_val.as_string() {
        return Ok(Some(s.into_bytes()));
    }

    // Uint8Array → copy to Vec<u8>
    if let Some(arr) = body_val.dyn_ref::<Uint8Array>() {
        return Ok(Some(arr.to_vec()));
    }

    // ArrayBuffer → wrap in Uint8Array → copy to Vec<u8>
    if let Some(buf) = body_val.dyn_ref::<js_sys::ArrayBuffer>() {
        let arr = Uint8Array::new(buf);
        return Ok(Some(arr.to_vec()));
    }

    Err(FetchError::Http(
        "unsupported body type (expected string, Uint8Array, or ArrayBuffer)".into(),
    ))
}

// Response serialisation (Rust → JS plain object)

/// Serialise an `HttpResponse` into a plain JS object for Comlink transfer.
///
/// Shape: `{ body: Uint8Array, status: number, statusText: string, headers: Array<[string, string]> }`
///
/// `headers` is a sequence of `[name, value]` pairs (not a record) so that
/// repeated names like `Set-Cookie`, `Vary`, `Link`, or `WWW-Authenticate`
/// survive the hop. The JS layer feeds it straight into `new Headers(raw.headers)`,
/// which accepts both shapes.
///
/// The TS layer reconstructs a native browser `Response` from this:
/// ```js
/// new Response(raw.body, {
///   status: raw.status,
///   statusText: raw.statusText,
///   headers: new Headers(raw.headers),
/// })
/// ```
#[cfg(feature = "fetch")]
fn serialise_response(resp: &HttpResponse) -> Result<JsValue, FetchError> {
    let obj = Object::new();
    let body = Uint8Array::from(resp.body.as_slice());

    set_prop(&obj, "body", &body)?;
    set_prop(&obj, "status", &JsValue::from(resp.status))?;
    set_prop(&obj, "statusText", &JsValue::from_str(&resp.status_text))?;

    let headers_arr = Array::new();
    for (k, v) in &resp.headers {
        let pair = Array::new();
        pair.push(&JsValue::from_str(k));
        pair.push(&JsValue::from_str(v));
        headers_arr.push(&pair);
    }
    set_prop(&obj, "headers", &headers_arr)?;

    Ok(obj.into())
}

/// Helper: set a property on a JS object via `Reflect.set`.
#[cfg(feature = "fetch")]
fn set_prop(obj: &Object, key: &str, val: &JsValue) -> Result<(), FetchError> {
    Reflect::set(obj, &JsValue::from_str(key), val)
        .map(|_| ())
        .map_err(|e| FetchError::Js(format!("failed to set '{key}': {e:?}")))
}

/// The Fetch standard's redirect statuses.
#[cfg(feature = "fetch")]
fn is_redirect_status(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

/// Whether the URL scheme is one we'll forward to.
#[cfg(feature = "fetch")]
fn is_http_scheme(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
}

/// HTTP methods we're willing to retry without operator-visible side-effects.
/// Matches RFC 9110's idempotent set minus TRACE (which we'd never send).
#[cfg(feature = "fetch")]
fn is_idempotent(method: &str) -> bool {
    matches!(
        method.to_ascii_uppercase().as_str(),
        "GET" | "HEAD" | "OPTIONS" | "PUT" | "DELETE"
    )
}

/// Drop credential-bearing headers when a redirect crosses origins.
#[cfg(feature = "fetch")]
fn strip_sensitive_headers(headers: &mut Vec<(String, String)>) {
    const SENSITIVE: &[&str] = &["authorization", "cookie", "proxy-authorization"];
    headers.retain(|(k, _)| !SENSITIVE.iter().any(|name| k.eq_ignore_ascii_case(name)));
}

#[cfg(feature = "fetch")]
fn redirect_changes_to_get(status: u16, method: &str) -> bool {
    match status {
        301 | 302 => method.eq_ignore_ascii_case("POST"),
        303 => !method.eq_ignore_ascii_case("GET") && !method.eq_ignore_ascii_case("HEAD"),
        _ => false,
    }
}

/// The Fetch standard's request-body header names.
#[cfg(feature = "fetch")]
fn strip_body_headers(headers: &mut Vec<(String, String)>) {
    const BODY_HEADERS: &[&str] = &[
        "content-encoding",
        "content-language",
        "content-length",
        "content-location",
        "content-type",
    ];
    headers.retain(|(k, _)| !BODY_HEADERS.iter().any(|name| k.eq_ignore_ascii_case(name)));
}

#[cfg(all(test, feature = "fetch"))]
mod tests {
    use super::*;

    #[test]
    fn redirect_changes_only_the_fetch_standard_cases_to_get() {
        assert!(redirect_changes_to_get(301, "POST"));
        assert!(redirect_changes_to_get(302, "POST"));
        assert!(!redirect_changes_to_get(301, "PUT"));
        assert!(!redirect_changes_to_get(302, "DELETE"));
        assert!(redirect_changes_to_get(303, "PUT"));
        assert!(!redirect_changes_to_get(303, "HEAD"));
        assert!(!redirect_changes_to_get(307, "POST"));
        assert!(!redirect_changes_to_get(308, "POST"));
    }

    #[test]
    fn body_headers_are_removed_and_others_kept() {
        let mut headers = vec![
            ("Content-Length".to_string(), "42".to_string()),
            ("content-type".to_string(), "application/json".to_string()),
            ("accept".to_string(), "*/*".to_string()),
        ];
        strip_body_headers(&mut headers);
        assert_eq!(headers, vec![("accept".to_string(), "*/*".to_string())]);
    }

    #[test]
    fn redirect_mode_parses_fetch_values() {
        assert_eq!(RedirectMode::parse("follow").unwrap(), RedirectMode::Follow);
        assert_eq!(RedirectMode::parse("error").unwrap(), RedirectMode::Error);
        assert_eq!(RedirectMode::parse("manual").unwrap(), RedirectMode::Manual);
        assert!(RedirectMode::parse("Follow").is_err());
    }

    #[test]
    fn redirect_statuses_match_fetch() {
        for status in [301, 302, 303, 307, 308] {
            assert!(is_redirect_status(status));
        }
        for status in [200, 300, 304, 305, 306, 309, 400] {
            assert!(!is_redirect_status(status));
        }
    }
}
