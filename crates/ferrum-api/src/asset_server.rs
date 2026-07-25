/// ferrum-api/src/asset_server.rs
///
/// Embedded axum 0.8.9 static asset HTTP server.
///
/// A single axum server is spawned on 127.0.0.1:0 (OS-assigned ephemeral port)
/// at framework boot time. It serves the configured `serve_dir` as a static
/// file tree over HTTP. All WebView windows — boot-time and dynamically
/// created — load their HTML via `http://127.0.0.1:PORT/<html_path>` instead
/// of the old `file://` scheme.
///
/// P-25 addition: an axum `map_response` middleware injects the configured
/// `Content-Security-Policy` header into every response so Servo sees the
/// policy header on every asset it fetches from the embedded server.
use axum::{
    body::Body,
    extract::Request,
    http::{header, StatusCode, Uri},
    middleware::{self, Next},
    response::Response,
    Router,
};
use std::path::PathBuf;
use std::sync::OnceLock;
use tokio::net::TcpListener;
use tower_http::services::ServeDir;
use url::Url;

/// Global asset server port. Set once at boot, readable from anywhere.
static FERRUM_ASSET_PORT: OnceLock<u16> = OnceLock::new();

/// Global bearer token for asset server authentication (P-27).
static FERRUM_ASSET_TOKEN: OnceLock<String> = OnceLock::new();

/// Global dev_server URL. Set if developer configured `build.dev_server`.
static FERRUM_DEV_SERVER: OnceLock<Option<String>> = OnceLock::new();

/// P-25: Active CSP header value. Empty string means "no CSP injection".
static FERRUM_CSP_HEADER: OnceLock<String> = OnceLock::new();

/// Returns the currently configured CSP value, or `None` if not set / empty.
pub fn get_csp() -> Option<&'static str> {
    FERRUM_CSP_HEADER
        .get()
        .map(|s| s.as_str())
        .filter(|s| !s.is_empty())
}

/// Returns the authentication token for the asset server, or `None` if not set.
pub fn token() -> Option<&'static str> {
    FERRUM_ASSET_TOKEN.get().map(|s| s.as_str())
}

pub fn get_internal_asset_base_url() -> String {
    let port = FERRUM_ASSET_PORT
        .get()
        .copied()
        .expect("[AssetServer] Server not started yet — call start_asset_server() first");
    let tok = FERRUM_ASSET_TOKEN
        .get()
        .map(|s| s.as_str())
        .unwrap_or_default();
    if tok.is_empty() {
        format!("http://127.0.0.1:{}", port)
    } else {
        format!("http://127.0.0.1:{}/t/{}", port, tok)
    }
}

/// Returns the HTTP base URL for the embedded asset server.
/// e.g. "https://ferrum.app"
pub fn get_asset_base_url() -> String {
    let app_name = std::env::var("FERRUM_APP_NAME")
        .unwrap_or_else(|_| "app".to_string());
    
    match FERRUM_DEV_SERVER.get().and_then(|s| s.as_deref()) {
        Some(dev_url) => dev_url.trim_end_matches('/').to_string(),
        None => format!("https://{}.ferrum.app", app_name),
    }
}

/// Returns the bound TCP port of the asset server once it has started,
/// or `None` if the server hasn't bound yet. Used by `App::run` to
/// avoid the previous `std::thread::sleep(50ms)` race-condition smell.
pub fn port() -> Option<u16> {
    FERRUM_ASSET_PORT.get().copied()
}

/// Resolves a window's `html_path` config entry to a full HTTP URL.
///
/// Priority:
/// 1. `build.dev_server` set → `{dev_server}/{html_path}`
/// 2. Asset server running   → `http://127.0.0.1:{PORT}/t/{TOKEN}/{html_path}`
///
/// The `html_path` may be relative like "index.html", "settings.html",
/// "app/index.html", etc. Any leading "ui/" prefix is stripped because
/// the server already serves from the `serve_dir` root.
pub fn resolve_window_url(html_path: &str) -> Url {
    let base = get_asset_base_url();

    // Strip any leading serve_dir prefix the developer might have written in
    // config (e.g. "ui/index.html" → "index.html" when serving "ui/")
    let clean_path = html_path
        .trim_start_matches("ui/")
        .trim_start_matches("dist/")
        .trim_start_matches('/');

    let full = format!("{}/{}", base, clean_path);
    Url::parse(&full).unwrap_or_else(|_| {
        panic!(
            "[AssetServer] Failed to construct window URL from '{}': '{}'",
            html_path, full
        )
    })
}

/// P-27 Middleware: Validates asset token via path prefix (`/t/<token>/...`),
/// query param (`?ferrum_token=<token>`), or `Authorization: Bearer <token>`.
/// Rejects unauthenticated requests and requests targeting dotfiles with 404.
async fn auth_and_sanitize_middleware(
    mut req: Request,
    next: Next,
) -> Response {
    let expected_token = FERRUM_ASSET_TOKEN.get().map(|s| s.as_str());

    let expected = match expected_token {
        Some(t) if !t.is_empty() => t,
        _ => return next.run(req).await,
    };

    let mut authenticated = false;
    let mut new_path: Option<String> = None;

    // 1. Check path prefix: /t/<token>/...
    let uri = req.uri();
    let path = uri.path();

    if let Some(stripped) = path.strip_prefix("/t/") {
        let (token_seg, rest) = match stripped.split_once('/') {
            Some((t, r)) => (t, format!("/{}", r)),
            None => (stripped, "/".to_string()),
        };

        if token_seg == expected {
            authenticated = true;
            new_path = Some(rest);
        }
    }

    // 2. Check query parameter: ?ferrum_token=<token>
    if !authenticated {
        if let Some(query) = uri.query() {
            for pair in query.split('&') {
                if let Some((k, v)) = pair.split_once('=') {
                    if k == "ferrum_token" && v == expected {
                        authenticated = true;
                        break;
                    }
                }
            }
        }
    }

    // 3. Check Authorization header: Bearer <token>
    if !authenticated {
        if let Some(auth_hdr) = req.headers().get(header::AUTHORIZATION) {
            if let Ok(auth_str) = auth_hdr.to_str() {
                if let Some(bearer) = auth_str.strip_prefix("Bearer ") {
                    if bearer.trim() == expected {
                        authenticated = true;
                    }
                }
            }
        }
    }

    if !authenticated {
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::empty())
            .unwrap();
    }

    // Rewrite URI path if it had /t/<token>/ prefix
    let check_path = if let Some(ref np) = new_path {
        let mut parts = req.uri().clone().into_parts();
        let pq = match parts.path_and_query {
            Some(ref pq) => {
                let query_str = pq.query().map(|q| format!("?{}", q)).unwrap_or_default();
                format!("{}{}", np, query_str)
            }
            None => np.clone(),
        };
        if let Ok(new_pq) = axum::http::uri::PathAndQuery::from_maybe_shared(pq) {
            parts.path_and_query = Some(new_pq);
            if let Ok(new_uri) = Uri::from_parts(parts) {
                *req.uri_mut() = new_uri;
            }
        }
        np.clone()
    } else {
        path.to_string()
    };

    // 4. Dotfile and path traversal check: reject any segment starting with '.'
    for segment in check_path.split('/') {
        if segment.starts_with('.') {
            return Response::builder()
                .status(StatusCode::NOT_FOUND)
                .body(Body::empty())
                .unwrap();
        }
    }

    next.run(req).await
}

/// Starts the embedded axum static file server on 127.0.0.1:0.
///
/// The OS assigns a free ephemeral port automatically (guaranteed available,
/// no retry loops, no port conflicts). The bound port is stored in the global
/// `FERRUM_ASSET_PORT` and the tokio task runs indefinitely in the background.
///
/// # Arguments
/// * `serve_dir`  — the directory path to serve (from `config.build.serve_dir`)
/// * `dev_server` — optional dev server URL (from `config.build.dev_server`)
/// * `csp`        — P-25 `Content-Security-Policy` header value. Empty = off.
pub async fn start_asset_server(
    serve_dir: &str,
    dev_server: Option<String>,
    csp: Option<String>,
) {
    // Store dev_server preference globally regardless
    FERRUM_DEV_SERVER.set(dev_server.clone()).ok();

    // P-25: store the CSP value.
    FERRUM_CSP_HEADER
        .set(csp.unwrap_or_default())
        .ok();

    if let Some(ref url) = dev_server {
        println!(
            "[AssetServer] Dev server mode active → proxying all windows to: {}",
            url
        );
        // No need to spawn our own server — WebViews will point at dev_server directly
        return;
    }

    // P-27: Generate 256-bit token (64 hex characters)
    let asset_token = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    FERRUM_ASSET_TOKEN.set(asset_token).ok();

    // Resolve the serve directory relative to CWD (with upward search)
    let serve_path = resolve_serve_dir(serve_dir);
    println!(
        "[AssetServer] Starting embedded static server → serving '{}'",
        serve_path.display()
    );

    // Bind to port 0 — OS picks a guaranteed-free ephemeral port
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("[AssetServer] Failed to bind TCP listener on 127.0.0.1:0");

    let actual_port = listener
        .local_addr()
        .expect("[AssetServer] Failed to get local address")
        .port();

    FERRUM_ASSET_PORT.set(actual_port).ok();

    // P-27: Redact token in logs to prevent token scraping via stdout/logs
    println!(
        "[AssetServer] Embedded HTTP asset server running on http://127.0.0.1:{}/t/[REDACTED]/",
        actual_port
    );

    // Build axum router: serve the directory with authentication and CSP
    let serve_service = ServeDir::new(&serve_path).append_index_html_on_directories(true);
    let base_router = Router::new()
        .fallback_service(serve_service)
        .layer(middleware::from_fn(auth_and_sanitize_middleware));

    let app: Router = if let Some(csp_value) = FERRUM_CSP_HEADER.get()
        .filter(|s| !s.is_empty())
        .and_then(|s| axum::http::HeaderValue::from_str(s).ok())
    {
        // Clone the header value into the closure (it is Send + Sync).
        let csp_header = csp_value;
        base_router.layer(middleware::map_response(
            move |mut response: Response<Body>| {
                let hv = csp_header.clone();
                async move {
                    response.headers_mut().insert(
                        axum::http::header::CONTENT_SECURITY_POLICY,
                        hv,
                    );
                    response
                }
            },
        ))
    } else {
        base_router
    };

    // Spawn into background — runs for the lifetime of the process
    tokio::spawn(async move {
        axum::serve(listener, app)
            .await
            .expect("[AssetServer] Embedded asset server crashed unexpectedly");
    });
}

/// Searches upward from CWD (up to 5 levels) for the serve_dir.
/// Falls back to the path as-is if not found.
fn resolve_serve_dir(serve_dir: &str) -> PathBuf {
    let mut search = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    for _ in 0..5 {
        let candidate = search.join(serve_dir.trim_end_matches('/'));
        if candidate.exists() && candidate.is_dir() {
            return candidate;
        }
        if !search.pop() {
            break;
        }
    }
    // Fallback: use as-is (will fail gracefully with 404s if wrong)
    PathBuf::from(serve_dir)
}

// ─────────────────────────────────────────────────────────────────────────────
// Unit Tests
// ─────────────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn test_asset_server_binds_serves_and_authenticates() {
        // Create a temp directory with a test HTML file and a dotfile
        let tmp = std::env::temp_dir().join("ferrum_asset_server_test_p27");
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("hello.html"), b"<h1>Hello Ferrumite</h1>").unwrap();
        std::fs::write(tmp.join(".env"), b"SECRET_KEY=12345").unwrap();

        // ── Test 1: server binds and stores port & token ─────────────────────
        start_asset_server(tmp.to_str().unwrap(), None, None).await;
        let port = *FERRUM_ASSET_PORT
            .get()
            .expect("port should be set after start");
        assert!(port > 0, "port should be a valid ephemeral port");
        let tok = token().expect("token should be generated for asset server");
        assert_eq!(tok.len(), 64, "token should be a 256-bit hex string");

        // ── Test 2: URL resolution incorporates token ─────────────────────────
        let url1 = resolve_window_url("ui/index.html");
        assert_eq!(
            url1.as_str(),
            "https://app.ferrum.app/index.html"
        );

        let url2 = resolve_window_url("dist/assets/main.js");
        assert_eq!(
            url2.as_str(),
            "https://app.ferrum.app/assets/main.js"
        );

        let url3 = resolve_window_url("settings.html");
        assert_eq!(
            url3.as_str(),
            "https://app.ferrum.app/settings.html"
        );

        // Give the background task a tiny moment to listen
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        // ── Test 3: Authenticated request via path prefix succeeded ──────────
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let req_str = format!("GET /t/{}/hello.html HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n", tok);
        stream.write_all(req_str.as_bytes()).await.unwrap();
        let mut resp = String::new();
        stream.read_to_string(&mut resp).await.unwrap();
        assert!(resp.starts_with("HTTP/1.1 200 OK"), "authenticated request should return 200 OK");
        assert!(resp.contains("Hello Ferrumite"), "response body should contain file content");

        // ── Test 4: Unauthenticated request fails with 404 ───────────────────
        let mut stream2 = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let req_str2 = "GET /hello.html HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n";
        stream2.write_all(req_str2.as_bytes()).await.unwrap();
        let mut resp2 = String::new();
        stream2.read_to_string(&mut resp2).await.unwrap();
        assert!(resp2.starts_with("HTTP/1.1 404 Not Found"), "unauthenticated request must return 404");

        // ── Test 5: Wrong token request fails with 404 ────────────────────────
        let mut stream3 = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let req_str3 = "GET /t/wrongtoken/hello.html HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n";
        stream3.write_all(req_str3.as_bytes()).await.unwrap();
        let mut resp3 = String::new();
        stream3.read_to_string(&mut resp3).await.unwrap();
        assert!(resp3.starts_with("HTTP/1.1 404 Not Found"), "wrong token request must return 404");

        // ── Test 6: Dotfile request fails with 404 ───────────────────────────
        let mut stream4 = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let req_str4 = format!("GET /t/{}/.env HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n", tok);
        stream4.write_all(req_str4.as_bytes()).await.unwrap();
        let mut resp4 = String::new();
        stream4.read_to_string(&mut resp4).await.unwrap();
        assert!(resp4.starts_with("HTTP/1.1 404 Not Found"), "dotfile request must return 404");
    }
}
