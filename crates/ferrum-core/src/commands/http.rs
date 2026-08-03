//! `http:fetch` invoke command handler (P-28 SSRF guard + body cap).

use super::*;

const MAX_HTTP_BODY_BYTES: usize = 10 * 1024 * 1024;
const MAX_HTTP_REQUEST_BODY_BYTES: usize = 10 * 1024 * 1024;
const MAX_HTTP_HEADERS: usize = 128;
const MAX_HTTP_HEADER_BYTES: usize = 64 * 1024;
const MAX_HTTP_TIMEOUT_MS: u64 = 120_000;

pub fn register_http_commands(
    router: &Arc<FerrumIpcRouter>,
    enforcer: &Arc<crate::host::enforcer::CentralizedCapabilityEnforcer>,
    proxy_registry: &Arc<ferrum_net::ProxyRegistry>,
) {
    let enforcer = Arc::clone(enforcer);
    let proxy_registry = Arc::clone(proxy_registry);

    router.register_command("http:fetch".to_string(), move |args: serde_json::Value| {
        let fetch_args: HttpFetchArgs = serde_json::from_value(args)
            .map_err(|e| serde_json::json!({ "err": format!("bad payload: {e}") }))?;

        // P-28: SSRF guard runs *before* the enforcer. The
        // user-supplied `network:fetch` rule cannot override the
        // hard block on private/loopback hosts. We surface the
        // precise rejection reason so the shim can log it; the
        // guard's structured error is the only place these strings
        // are produced so they are stable for CI assertions.
        if let Err(rejection) = crate::ssrf_guard::ssrf_check(&fetch_args.url) {
            return Err(serde_json::json!({
                "err": format!("SSRF guard rejected http:fetch: {rejection}")
            }));
        }

        validate_fetch_limits(&fetch_args)?;

        let method_raw = fetch_args.method.as_deref().unwrap_or("GET");
        let method_upper = method_raw.trim().to_uppercase();

        if !enforcer.verify_network_permission("network:fetch", &fetch_args.url, &method_upper) {
            return Err(serde_json::Value::String(
                "Permission denied: network:fetch".to_string(),
            ));
        }

        let parsed_url = url::Url::parse(&fetch_args.url)
            .map_err(|e| serde_json::Value::String(format!("invalid URL: {e}")))?;

        let method = reqwest::Method::from_bytes(method_upper.as_bytes())
            .map_err(|e| serde_json::Value::String(format!("invalid HTTP method: {e}")))?;

        let proxy_client = proxy_registry
            .client(None)
            .map_err(|e| serde_json::Value::String(format!("proxy error: {e}")))?;

        let mut req_builder = proxy_client
            .request(method, parsed_url)
            .map_err(|e| serde_json::Value::String(format!("request build error: {e}")))?;

        if let Some(headers) = fetch_args.headers {
            for (k, v) in headers {
                if let (Ok(header_name), Ok(header_val)) = (
                    reqwest::header::HeaderName::from_bytes(k.as_bytes()),
                    reqwest::header::HeaderValue::from_str(&v),
                ) {
                    req_builder = req_builder.header(header_name, header_val);
                }
            }
        }

        if let Some(body) = fetch_args.body {
            req_builder = req_builder.body(body);
        }

        let timeout_ms = fetch_args.timeout_ms.unwrap_or(30_000);
        req_builder = req_builder.timeout(std::time::Duration::from_millis(timeout_ms));

        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = tx.send(Err(format!("failed to build runtime: {e}")));
                    return;
                }
            };
            let res = rt.block_on(async {
                let response = req_builder
                    .send()
                    .await
                    .map_err(|e| format!("HTTP request failed: {e}"))?;
                let status = response.status().as_u16();

                let mut resp_headers = std::collections::HashMap::new();
                for (k, v) in response.headers() {
                    if let Ok(val_str) = v.to_str() {
                        resp_headers.insert(k.as_str().to_string(), val_str.to_string());
                    }
                }

                if response
                    .content_length()
                    .is_some_and(|len| len > MAX_HTTP_BODY_BYTES as u64)
                {
                    return Err("response body exceeds maximum allowed size (10 MiB)".to_string());
                }

                let mut response = response;
                let mut bytes = Vec::new();
                while let Some(chunk) = response
                    .chunk()
                    .await
                    .map_err(|e| format!("failed to read response body: {e}"))?
                {
                    if bytes.len().saturating_add(chunk.len()) > MAX_HTTP_BODY_BYTES {
                        return Err(
                            "response body exceeds maximum allowed size (10 MiB)".to_string()
                        );
                    }
                    bytes.extend_from_slice(&chunk);
                }

                let body_text = String::from_utf8_lossy(&bytes).to_string();
                use base64::Engine;
                let body_b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);

                Ok((status, resp_headers, body_text, body_b64))
            });
            let _ = tx.send(res);
        });

        let (status, resp_headers, body_text, body_b64) = rx
            .recv()
            .map_err(|_| serde_json::Value::String("request thread panicked".to_string()))?
            .map_err(serde_json::Value::String)?;

        let is_ok = (200..300).contains(&status);
        Ok(serde_json::json!({
            "status": status,
            "ok": is_ok,
            "headers": resp_headers,
            "body": body_text,
            "body_text": body_text,
            "body_b64": body_b64
        }))
    });
}

fn validate_fetch_limits(args: &impl FetchLimits) -> Result<(), serde_json::Value> {
    if args
        .timeout_ms()
        .is_some_and(|timeout| timeout == 0 || timeout > MAX_HTTP_TIMEOUT_MS)
    {
        return Err(serde_json::json!({
            "err": format!("timeout_ms must be between 1 and {MAX_HTTP_TIMEOUT_MS}")
        }));
    }
    if args.body_len() > MAX_HTTP_REQUEST_BODY_BYTES {
        return Err(
            serde_json::json!({ "err": "request body exceeds maximum allowed size (10 MiB)" }),
        );
    }
    if args.header_count() > MAX_HTTP_HEADERS || args.header_bytes() > MAX_HTTP_HEADER_BYTES {
        return Err(serde_json::json!({ "err": "request headers exceed framework limits" }));
    }
    Ok(())
}

trait FetchLimits {
    fn timeout_ms(&self) -> Option<u64>;
    fn body_len(&self) -> usize;
    fn header_count(&self) -> usize;
    fn header_bytes(&self) -> usize;
}

#[derive(serde::Deserialize)]
struct HttpFetchArgs {
    url: String,
    method: Option<String>,
    headers: Option<std::collections::HashMap<String, String>>,
    body: Option<String>,
    timeout_ms: Option<u64>,
}

impl FetchLimits for HttpFetchArgs {
    fn timeout_ms(&self) -> Option<u64> {
        self.timeout_ms
    }
    fn body_len(&self) -> usize {
        self.body.as_ref().map_or(0, String::len)
    }
    fn header_count(&self) -> usize {
        self.headers
            .as_ref()
            .map_or(0, std::collections::HashMap::len)
    }
    fn header_bytes(&self) -> usize {
        self.headers.as_ref().map_or(0, |headers| {
            headers
                .iter()
                .map(|(key, value)| key.len() + value.len())
                .sum()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args() -> HttpFetchArgs {
        HttpFetchArgs {
            url: "https://example.com".into(),
            method: Some("GET".into()),
            headers: None,
            body: None,
            timeout_ms: Some(30_000),
        }
    }

    #[test]
    fn fetch_limits_reject_unbounded_inputs() {
        let mut request = args();
        request.timeout_ms = Some(MAX_HTTP_TIMEOUT_MS + 1);
        assert!(validate_fetch_limits(&request).is_err());

        request = args();
        request.body = Some("x".repeat(MAX_HTTP_REQUEST_BODY_BYTES + 1));
        assert!(validate_fetch_limits(&request).is_err());

        request = args();
        request.headers = Some(
            (0..=MAX_HTTP_HEADERS)
                .map(|index| (format!("x-header-{index}"), "v".into()))
                .collect(),
        );
        assert!(validate_fetch_limits(&request).is_err());
    }

    #[test]
    fn fetch_limits_accept_documented_boundaries() {
        let mut request = args();
        request.timeout_ms = Some(MAX_HTTP_TIMEOUT_MS);
        request.body = Some("x".repeat(MAX_HTTP_REQUEST_BODY_BYTES));
        assert!(validate_fetch_limits(&request).is_ok());
    }
}
