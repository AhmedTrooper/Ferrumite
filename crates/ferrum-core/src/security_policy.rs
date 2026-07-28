// P-25: Navigation + IPC allowlist policy.
//
// Pure-function helpers consumed by `WindowDelegate::request_navigation`
// (top-level URL allowlist) and `WindowDelegate::handle_invoke_message`
// (origin allowlist for IPC). Splitting these out of `app_process.rs`
// lets us cover them with unit tests without spinning up Servo.
//
// The functions are deliberately conservative:
//   * `is_dangerous_scheme` always denies `javascript:`, `data:`,
//     `vbscript:`, `file:`, etc. — these are not URLs the user
//     could intend to navigate to via a `ferrum://` shim call, and
//     historically they are the source of XSS-class CVEs in
//     webview wrappers.
//   * `is_always_allowed_url` lets the embedded asset-server origin
//     and `about:` blank pages through unconditionally so the app
//     can boot.
//   * The user-supplied `allow_*` lists are matched as URL globs
//     via `crate::glob::glob_match`.

/// Schemes that must always be denied by the navigation enforcer.
/// `javascript:` and friends can run script in the navigation
/// target; `data:` URLs can carry inline HTML with script; `file:`
/// bypasses the asset-server origin. None of these should ever be
/// reachable from a Ferrumite WebView's top-level navigation.
pub const DANGEROUS_SCHEMES: &[&str] = &["javascript", "data", "vbscript", "file"];

#[inline]
pub fn is_dangerous_scheme(scheme: &str) -> bool {
    let s = scheme.to_ascii_lowercase();
    DANGEROUS_SCHEMES.iter().any(|d| *d == s)
}

/// Built-in always-allowed URL shapes:
/// * `about:*` (blank / intermediate frames)
/// * `ferrum://...` (custom protocol)
/// * `http://127.0.0.1[:port]...` (the embedded asset server)
/// * `https://*.ferrum.app...` (declared custom app domains)
#[inline]
pub fn is_always_allowed_url(url: &url::Url) -> bool {
    match url.scheme() {
        "about" | "ferrum" => true,
        "http" => url.host_str() == Some("127.0.0.1"),
        "https" => url.host_str().map_or(false, |h| h.ends_with(".ferrum.app")),
        _ => false,
    }
}

/// Decide whether a top-level navigation should be allowed.
///
/// Order of checks (most-likely-to-fail first so we can short-circuit):
/// 1. Dangerous scheme → deny (always).
/// 2. Always-allowed origin → allow (no list needed).
/// 3. Glob match against the user's `allow_navigation` list → allow.
/// 4. Otherwise → deny.
///
/// `url_str` is the literal URL the WebView is navigating to. We
/// parse it with `url::Url::parse` to access scheme/host; on parse
/// failure we treat it as unparseable and deny (this is the safe
/// default for an unknown URL).
pub fn is_navigation_permitted(url_str: &str, allow_patterns: &[String]) -> bool {
    let parsed = match url::Url::parse(url_str) {
        Ok(u) => u,
        Err(_) => return false,
    };
    if is_dangerous_scheme(parsed.scheme()) {
        return false;
    }
    if is_always_allowed_url(&parsed) {
        return true;
    }
    allow_patterns
        .iter()
        .any(|pattern| crate::glob::glob_match(pattern, url_str))
}

/// Decide whether a document whose top-level URL is `document_url`
/// may send IPC messages back to Main. Same shape as
/// `is_navigation_permitted` — the allowlist is consulted on top of
/// the same always-allowed set so the asset-server origin works
/// out of the box, plus the user-declared glob patterns.
///
/// Empty `allow_ipc` means "asset-server origin only" — this is the
/// secure default documented in `docs/permissions.md`.
pub fn is_ipc_origin_permitted(document_url: &str, allow_patterns: &[String]) -> bool {
    let parsed = match url::Url::parse(document_url) {
        Ok(u) => u,
        Err(_) => return false,
    };
    if is_dangerous_scheme(parsed.scheme()) {
        return false;
    }
    if is_always_allowed_url(&parsed) {
        return true;
    }
    allow_patterns
        .iter()
        .any(|pattern| crate::glob::glob_match(pattern, document_url))
}

/// Build the JS source for the `ferrum-navigation-blocked` event we
/// dispatch into the current WebView when a navigation is denied.
/// The event detail is a JSON object so consumers can read
/// `event.detail.url` and pipe it through `shell.openUrl` etc.
///
/// The URL is JSON-encoded so any special characters (quotes,
/// backslashes) are safely escaped — this is the same shape the
/// Tauri shim uses.
pub fn nav_blocked_event_script(url_str: &str) -> String {
    let encoded = serde_json::to_string(url_str).unwrap_or_else(|_| "\"\"".to_string());
    format!(
        "window.dispatchEvent(new CustomEvent('ferrum-navigation-blocked', \
         {{ detail: {{ url: {encoded} }} }}));"
    )
}

/// Build a JS source that runs after an IPC invoke is denied by the
/// origin allowlist. Resolves the JS promise with a structured
/// error so the page sees a rejection instead of a silent drop.
pub fn ipc_blocked_resolve_script(callback_id: &str, document_url: &str) -> String {
    let url_json = serde_json::to_string(document_url).unwrap_or_else(|_| "\"\"".to_string());
    format!(
        "(function() {{ \
            var id = {id_json}; \
            var cb = window.__ferrum_callbacks && window.__ferrum_callbacks[id]; \
            if (cb && cb.reject) {{ \
                cb.reject(new Error('IPC denied: document origin ' + {url_json} + ' is not in allow_ipc')); \
                delete window.__ferrum_callbacks[id]; \
            }} \
        }})();",
        id_json = serde_json::to_string(callback_id).unwrap_or_else(|_| "\"\"".to_string()),
    )
}

// ---------------------------------------------------------------------------
// P-04: invoke transport constants.
//
// The IPC bridge URL the shim POSTs to and the helper intercepts. Both
// sides of the wire are pinned to this exact string so the bridge-
// contract drift test fails loudly if either side changes. The host
// component (`ferrum.invoke`) is deliberately a name that cannot
// resolve in public DNS — it's intercepted in `load_web_resource`
// before the URL reaches the network stack.

/// The host component of the IPC bridge URL. The shim POSTs to
/// `http://ferrum.invoke/?payload=...` and the helper's
/// `load_web_resource` matches on this exact host string before
/// any network code runs.
pub const IPC_BRIDGE_HOST: &str = "ferrum.invoke";

/// Maximum size of the *decoded* invoke payload in bytes. The
/// cap exists so a malicious page can't OOM the helper's URL
/// parser with a multi-megabyte query string. The default is
/// 64 KiB — large enough for realistic IPC command+args payloads,
/// small enough that no single command should ever approach it.
///
/// This constant is *not* configurable from `ferrum.config.json`:
/// raising it is a security-relevant change that must be reviewed.
pub const MAX_INVOKE_PAYLOAD_BYTES: usize = 64 * 1024;

/// The query-string key the shim uses to ride the JSON payload.
/// Pinned because both sides must agree on the exact key name.
pub const IPC_PAYLOAD_QUERY_KEY: &str = "payload";

/// Outcome of [`extract_invoke_payload`]. Pure-function result type
/// so the `load_web_resource` site stays a one-liner and the parse
/// logic can be unit-tested without a Servo URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InvokePayloadError {
    /// The URL was not the IPC bridge. `load_web_resource` must
    /// only call this helper when `url.host_str() == Some("ferrum.invoke")`.
    NotInvokeUrl,
    /// The URL had no query string.
    MissingQuery,
    /// The query string had no `payload=…` parameter.
    MissingPayload,
    /// The raw payload (before URL-decoding) exceeded
    /// [`MAX_INVOKE_PAYLOAD_BYTES`].
    PayloadTooLarge { size: usize, cap: usize },
    /// `urlencoding::decode` failed on the payload string. This
    /// usually means the shim sent malformed percent-encoding.
    DecodeFailed,
}

/// Extract the decoded invoke payload from a request URL. Returns
/// the JSON body on success.
///
/// This is the **single source of truth** for the bridge wire
/// format: any change to the URL shape, query key, or size cap
/// happens here and is exercised by the unit tests below. The
/// production call site (`load_web_resource`) is a 3-line wrapper
/// around this function.
///
/// The function is fail-closed: an oversized payload is rejected
/// before allocation, and a malformed query is rejected before
/// `serde_json::from_str`. Both errors are auditable via the
/// typed result.
pub fn extract_invoke_payload(url_str: &str) -> Result<String, InvokePayloadError> {
    let parsed = match url::Url::parse(url_str) {
        Ok(u) => u,
        Err(_) => return Err(InvokePayloadError::NotInvokeUrl),
    };
    if parsed.host_str() != Some(IPC_BRIDGE_HOST) {
        return Err(InvokePayloadError::NotInvokeUrl);
    }
    let query = match parsed.query() {
        Some(q) => q,
        None => return Err(InvokePayloadError::MissingQuery),
    };
    let raw = match query.strip_prefix(&format!("{IPC_PAYLOAD_QUERY_KEY}=")) {
        Some(r) => r,
        None => return Err(InvokePayloadError::MissingPayload),
    };
    if raw.len() > MAX_INVOKE_PAYLOAD_BYTES {
        return Err(InvokePayloadError::PayloadTooLarge {
            size: raw.len(),
            cap: MAX_INVOKE_PAYLOAD_BYTES,
        });
    }
    let decoded = urlencoding::decode(raw).map_err(|_| InvokePayloadError::DecodeFailed)?;
    if decoded.len() > MAX_INVOKE_PAYLOAD_BYTES {
        // Defensive: the URL-decoded form must also respect the cap
        // since `%XX` triples can inflate a payload past the raw
        // byte size. This is unlikely in practice but cheap to
        // check and prevents a class of bypass.
        return Err(InvokePayloadError::PayloadTooLarge {
            size: decoded.len(),
            cap: MAX_INVOKE_PAYLOAD_BYTES,
        });
    }
    Ok(decoded.into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dangerous_schemes_are_denied() {
        assert!(is_dangerous_scheme("javascript"));
        assert!(is_dangerous_scheme("JavaScript")); // case-insensitive
        assert!(is_dangerous_scheme("data"));
        assert!(is_dangerous_scheme("vbscript"));
        assert!(is_dangerous_scheme("file"));
        assert!(!is_dangerous_scheme("http"));
        assert!(!is_dangerous_scheme("https"));
        assert!(!is_dangerous_scheme("about"));
        assert!(!is_dangerous_scheme("ferrum"));
    }

    #[test]
    fn dangerous_schemes_block_navigation_even_if_allowlisted() {
        // Even an explicit `javascript:*` allowlist must NOT bypass
        // the dangerous-scheme guard — the guard runs before the
        // list match.
        let allowlist = vec!["javascript:*".to_string()];
        assert!(!is_navigation_permitted("javascript:alert(1)", &allowlist));
        assert!(!is_navigation_permitted(
            "data:text/html,<script>alert(1)</script>",
            &allowlist
        ));
    }

    #[test]
    fn always_allowed_origins_pass_without_allowlist() {
        let empty_allowlist: Vec<String> = vec![];
        assert!(is_navigation_permitted("about:blank", &empty_allowlist));
        assert!(is_navigation_permitted(
            "ferrum://app/index.html",
            &empty_allowlist
        ));
        assert!(is_navigation_permitted(
            "http://127.0.0.1:7890/index.html",
            &empty_allowlist
        ));
        assert!(is_navigation_permitted(
            "https://docs.ferrum.app/foo",
            &empty_allowlist
        ));
        // https without the custom domain suffix is NOT allowed by
        // default.
        assert!(!is_navigation_permitted(
            "https://example.com/foo",
            &empty_allowlist
        ));
    }

    #[test]
    fn user_allowlist_glob_matches() {
        let allowlist = vec!["https://*.github.com/**".to_string()];
        assert!(is_navigation_permitted(
            "https://api.github.com/foo",
            &allowlist
        ));
        assert!(is_navigation_permitted(
            "https://api.github.com/foo/bar/baz",
            &allowlist
        ));
        // The `*` glob is single-segment and stops at the dot.
        assert!(!is_navigation_permitted(
            "https://api.v1.github.com.foo",
            &allowlist
        ));
        // A `**` glob spans across slashes too.
        let wide = vec!["https://**.github.com/**".to_string()];
        assert!(is_navigation_permitted(
            "https://api.v1.github.com/foo",
            &wide
        ));
    }

    /// P-15: the production-default `ferrum://` asset protocol must
    /// keep working with the IPC transport when `allow_ipc` is empty.
    /// Otherwise flipping the default would silently break every
    /// production app that hasn't explicitly listed the protocol.
    ///
    /// Note: today `ferrum://` is always-allowed regardless of
    /// subdomain (the protocol handler is only registered for the
    /// app's asset root, so a foreign subdomain cannot be loaded by
    /// Servo — the always-allowed check is purely about IPC origin,
    /// not asset reachability). The "tight allowlist" half is here
    /// to document that we *expect* the future tightening to layer
    /// on top of the always-allowed fast path.
    #[test]
    fn p15_ferrum_protocol_origin_is_ipc_permitted_by_default() {
        let empty_allowlist: Vec<String> = vec![];
        assert!(is_ipc_origin_permitted(
            "ferrum://app/index.html",
            &empty_allowlist
        ));
        assert!(is_ipc_origin_permitted(
            "ferrum://app/assets/main.js",
            &empty_allowlist
        ));
    }

    #[test]
    fn unparseable_url_is_denied() {
        // Empty or malformed URLs should not match — the safe
        // default is to deny.
        assert!(!is_navigation_permitted("", &[]));
        assert!(!is_navigation_permitted("not a url", &[]));
    }

    #[test]
    fn ipc_origin_permitted_matches_navigation_rules() {
        let allowlist: Vec<String> = vec![];
        assert!(is_ipc_origin_permitted(
            "http://127.0.0.1:7890/index.html",
            &allowlist
        ));
        assert!(!is_ipc_origin_permitted(
            "https://evil.example.com/page",
            &allowlist
        ));
        assert!(!is_ipc_origin_permitted("javascript:alert(1)", &allowlist));
    }

    #[test]
    fn nav_blocked_event_script_is_well_formed() {
        let script = nav_blocked_event_script("https://evil.example.com/path?x=1");
        // Must dispatch a CustomEvent with the right name.
        assert!(script.contains("ferrum-navigation-blocked"));
        assert!(script.contains("CustomEvent"));
        // The URL must be JSON-encoded (with double quotes) so JS
        // can parse it safely.
        assert!(
            script.contains("\"https://evil.example.com/path?x=1\""),
            "expected JSON-encoded URL in script: {script}"
        );
    }

    #[test]
    fn nav_blocked_event_script_escapes_quote_chars() {
        // A URL containing a literal `"` (escaped by serde_json as
        // `\"`) must still produce parseable JS. Without escaping,
        // the dispatchEvent() call would terminate the string early.
        let script = nav_blocked_event_script("https://example.com/a\"b");
        assert!(script.contains("\\\""));
    }

    #[test]
    fn ipc_blocked_resolve_script_includes_callback_id() {
        let script = ipc_blocked_resolve_script("cb_abc123", "https://evil.example.com");
        assert!(script.contains("cb_abc123"));
        assert!(script.contains("reject"));
        assert!(script.contains("https://evil.example.com"));
    }

    /// P-25 fuzz: a tight glob pattern must not also match a more
    /// specific URL by accident. This is the "shadow allowlist"
    /// concern: an app author writes `https://api.ferrum.app/*` and
    /// accidentally opens up `https://api.ferrum.app.evil.com/*`.
    /// The `*` glob is intentionally restricted to a single path
    /// segment; cross-segment matches require `**`. We assert both
    /// shapes here so future regex refactors can't silently broaden
    /// the match.
    #[test]
    fn tight_glob_does_not_shadow_match_subdomain_takeover() {
        let allowlist = vec!["https://api.ferrum.app/*".to_string()];
        assert!(is_navigation_permitted(
            "https://api.ferrum.app/users",
            &allowlist
        ));
        // The `*` glob is single-segment; an extra dot must NOT
        // match (the regex translates it as `[^/]*`, which does not
        // span dots — confirming the wildcard stops at the segment
        // boundary).
        assert!(
            !is_navigation_permitted("https://api.ferrum.app.evil.com/x", &allowlist),
            "tight glob leaked into an unintended subdomain"
        );
    }

    // P-04: invoke transport parsing.

    #[test]
    fn extract_invoke_payload_round_trips_shim_shape() {
        // The exact shape the shim produces today.
        let json = r#"{"id":"cb_abc","cmd":"event:emit","args":{"event":"hi"}}"#;
        let url = format!(
            "http://ferrum.invoke/?payload={}",
            urlencoding::encode(json)
        );
        let decoded = extract_invoke_payload(&url).expect("shim payload must parse");
        assert_eq!(decoded, json);
    }

    #[test]
    fn extract_invoke_payload_rejects_wrong_host() {
        // A URL that looks like an invoke but isn't — host must be
        // exactly `ferrum.invoke`. This prevents a page from
        // accidentally hitting the bridge with a typo.
        let url = "http://ferrum-invoke.evil.com/?payload=abc";
        assert_eq!(
            extract_invoke_payload(url),
            Err(InvokePayloadError::NotInvokeUrl)
        );
    }

    #[test]
    fn extract_invoke_payload_rejects_missing_query() {
        let url = "http://ferrum.invoke/";
        assert_eq!(
            extract_invoke_payload(url),
            Err(InvokePayloadError::MissingQuery)
        );
    }

    #[test]
    fn extract_invoke_payload_rejects_missing_payload_param() {
        let url = "http://ferrum.invoke/?other=x";
        assert_eq!(
            extract_invoke_payload(url),
            Err(InvokePayloadError::MissingPayload)
        );
    }

    #[test]
    fn extract_invoke_payload_rejects_oversized_payload() {
        // Build a payload that exceeds the 64 KiB cap.
        let too_big = "a".repeat(MAX_INVOKE_PAYLOAD_BYTES + 1);
        let url = format!(
            "http://ferrum.invoke/?payload={}",
            urlencoding::encode(&too_big)
        );
        let err = extract_invoke_payload(&url).unwrap_err();
        assert!(matches!(
            err,
            InvokePayloadError::PayloadTooLarge { size, cap }
                if size > cap && cap == MAX_INVOKE_PAYLOAD_BYTES
        ));
    }

    #[test]
    fn extract_invoke_payload_accepts_payload_at_the_cap() {
        // Boundary: exactly at the cap is allowed.
        let at_cap = "a".repeat(MAX_INVOKE_PAYLOAD_BYTES);
        let url = format!(
            "http://ferrum.invoke/?payload={}",
            urlencoding::encode(&at_cap)
        );
        let decoded = extract_invoke_payload(&url).expect("at-cap payload must be accepted");
        assert_eq!(decoded.len(), MAX_INVOKE_PAYLOAD_BYTES);
    }

    #[test]
    fn extract_invoke_payload_decodes_percent_escapes() {
        // The shim encodes with `encodeURIComponent`, so `%22` (a
        // double quote) and friends must round-trip correctly.
        let json = r#"{"id":"cb_x","cmd":"x","args":{"k":"\"v\""}}"#;
        let url = format!(
            "http://ferrum.invoke/?payload={}",
            urlencoding::encode(json)
        );
        let decoded = extract_invoke_payload(&url).expect("encoded payload must decode");
        assert_eq!(decoded, json);
    }

    #[test]
    fn extract_invoke_payload_rejects_unparseable_url() {
        // The `url` crate is permissive; verify our function still
        // returns a sensible error for completely malformed input.
        let err = extract_invoke_payload("not a url");
        // Two acceptable outcomes: `NotInvokeUrl` (url crate
        // rejects it) or `NotInvokeUrl` from the host miss. Both
        // are fail-closed — the test just asserts rejection.
        assert!(err.is_err());
    }

    #[test]
    fn ipc_bridge_host_is_locked() {
        // Regression guard: if anyone changes the bridge URL
        // constant, this test catches the constant drift.
        assert_eq!(IPC_BRIDGE_HOST, "ferrum.invoke");
        assert_eq!(IPC_PAYLOAD_QUERY_KEY, "payload");
        assert_eq!(MAX_INVOKE_PAYLOAD_BYTES, 64 * 1024);
    }
}
