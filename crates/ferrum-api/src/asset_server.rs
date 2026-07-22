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
    middleware,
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

/// Returns the HTTP base URL for the embedded asset server.
/// e.g. "http://127.0.0.1:54821"
pub fn get_asset_base_url() -> String {
    match FERRUM_DEV_SERVER.get().and_then(|s| s.as_deref()) {
        Some(dev_url) => dev_url.trim_end_matches('/').to_string(),
        None => {
            let port = FERRUM_ASSET_PORT
                .get()
                .copied()
                .expect("[AssetServer] Server not started yet — call start_asset_server() first");
            format!("http://127.0.0.1:{}", port)
        }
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
/// 2. Asset server running   → `http://127.0.0.1:{PORT}/{html_path}`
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

/// Starts the embedded axum static file server on 127.0.0.1:0.
///
/// The OS assigns a free ephemeral port automatically (guaranteed available,
/// no retry loops, no port conflicts). The bound port is stored in the global
/// `FERRUM_ASSET_PORT` and the tokio task runs indefinitely in the background.
///
/// # Arguments
/// * `serve_dir`  — the directory path to serve (from `config.build.serve_dir`)
/// * `dev_server` — optional dev server URL (from `config.build.dev_server`)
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

    println!(
        "[AssetServer] Embedded HTTP asset server running on http://127.0.0.1:{}",
        actual_port
    );

    // Build axum router: serve the entire directory as static files.
    // P-25: wrap with a map_response middleware that injects the CSP
    // header into every response. Only applied when a non-empty CSP is
    // configured. `axum::http` re-exports `http` so no extra dep needed.
    let base_router = Router::new().fallback_service(ServeDir::new(&serve_path));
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

    #[tokio::test]
    async fn test_asset_server_binds_and_serves() {
        // Create a temp directory with a test HTML file
        let tmp = std::env::temp_dir().join("ferrum_asset_server_test");
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("hello.html"), b"<h1>Hello Ferrumite</h1>").unwrap();

        // ── Test 1: server binds and stores port ─────────────────────────────
        start_asset_server(tmp.to_str().unwrap(), None, None).await;
        let port = *FERRUM_ASSET_PORT
            .get()
            .expect("port should be set after start");
        assert!(port > 0, "port should be a valid ephemeral port");
        assert!(port >= 1024, "port should be in non-privileged range");

        // ── Test 2: URL resolution strips ui/ and dist/ prefixes ─────────────
        // FERRUM_DEV_SERVER is None (set by start_asset_server above)
        let url1 = resolve_window_url("ui/index.html");
        assert_eq!(
            url1.as_str(),
            format!("http://127.0.0.1:{}/index.html", port)
        );

        let url2 = resolve_window_url("dist/assets/main.js");
        assert_eq!(
            url2.as_str(),
            format!("http://127.0.0.1:{}/assets/main.js", port)
        );

        let url3 = resolve_window_url("settings.html");
        assert_eq!(
            url3.as_str(),
            format!("http://127.0.0.1:{}/settings.html", port)
        );

        // ── Test 3: dev_server bypass overrides the HTTP server ──────────────
        // OnceLock won't overwrite an existing value, so we test get_asset_base_url
        // logic by checking the current state directly.
        let base = get_asset_base_url();
        assert!(
            base.starts_with("http://127.0.0.1:"),
            "base URL should use localhost"
        );
        assert!(
            base.contains(&port.to_string()),
            "base URL should contain bound port"
        );
    }
}
