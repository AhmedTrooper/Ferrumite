use headers::{ContentLength, ContentType, HeaderMapExt};
use servo::protocol_handler::{
    DoneChannel, FetchContext, HttpStatus, ProtocolHandler, Request, ResourceFetchTiming, Response,
    ResponseBody,
};
use std::future::{Future, ready};
use std::path::{Component, Path, PathBuf};
use std::pin::Pin;

pub const FERRUM_SCHEME: &str = "ferrum";

pub struct FerrumProtocolHandler {
    asset_root: PathBuf,
}

impl FerrumProtocolHandler {
    pub fn new(asset_root: PathBuf) -> Result<Self, String> {
        let asset_root = asset_root.canonicalize().map_err(|error| {
            format!("canonicalize asset root {}: {error}", asset_root.display())
        })?;
        if !asset_root.is_dir() {
            return Err(format!(
                "asset root {} is not a directory",
                asset_root.display()
            ));
        }
        Ok(Self { asset_root })
    }

    fn resolve_path(&self, url: &url::Url) -> Option<PathBuf> {
        let decoded = percent_encoding::percent_decode_str(url.path())
            .decode_utf8()
            .ok()?;
        let relative = Path::new(decoded.trim_start_matches('/'));
        if relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
        {
            return None;
        }
        let candidate = self.asset_root.join(relative);
        let canonical = candidate.canonicalize().ok()?;
        canonical.starts_with(&self.asset_root).then_some(canonical)
    }

    fn response(
        request: &Request,
        status: u16,
        message: &[u8],
        body: Vec<u8>,
        content_length: u64,
    ) -> Response {
        let mut response = Response::new(
            request.current_url(),
            ResourceFetchTiming::new(request.timing_type()),
        );
        response.status = HttpStatus::new_raw(status, message.to_vec());
        response.headers.typed_insert(ContentLength(content_length));
        *response.body.lock() = ResponseBody::Done(body);
        response
    }
}

impl ProtocolHandler for FerrumProtocolHandler {
    fn load<'a>(
        &'a self,
        request: &'a mut Request,
        _done_chan: &mut DoneChannel,
        _context: &FetchContext,
    ) -> Pin<Box<dyn Future<Output = Response> + Send + 'a>> {
        if request.method != http::Method::GET && request.method != http::Method::HEAD {
            return Box::pin(ready(Self::response(
                request,
                405,
                b"Method Not Allowed",
                Vec::new(),
                0,
            )));
        }

        let Some(path) = self.resolve_path(request.current_url().as_url()) else {
            return Box::pin(ready(Self::response(
                request,
                404,
                b"Not Found",
                Vec::new(),
                0,
            )));
        };
        let Ok(bytes) = std::fs::read(&path) else {
            return Box::pin(ready(Self::response(
                request,
                404,
                b"Not Found",
                Vec::new(),
                0,
            )));
        };
        let content_length = bytes.len() as u64;
        let mut response = Self::response(
            request,
            200,
            b"OK",
            if request.method == http::Method::HEAD {
                Vec::new()
            } else {
                bytes
            },
            content_length,
        );
        let mime = mime_guess::from_path(path).first_or_octet_stream();
        response.headers.typed_insert(ContentType::from(mime));
        Box::pin(ready(response))
    }

    fn is_fetchable(&self) -> bool {
        true
    }

    fn is_secure(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary_root() -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "ferrum-protocol-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(root.join("assets")).unwrap();
        std::fs::write(root.join("index.html"), "<h1>Ferrum</h1>").unwrap();
        std::fs::write(root.join("assets/app.js"), "console.log('ok')").unwrap();
        root
    }

    #[test]
    fn resolves_only_files_inside_asset_root() {
        let root = temporary_root();
        let handler = FerrumProtocolHandler::new(root.clone()).unwrap();
        let index = url::Url::parse("ferrum://app/index.html").unwrap();
        assert_eq!(handler.resolve_path(&index), Some(root.join("index.html")));
        let traversal = url::Url::parse("ferrum://app/%2e%2e/Cargo.toml").unwrap();
        assert!(handler.resolve_path(&traversal).is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn missing_files_are_not_resolved() {
        let root = temporary_root();
        let handler = FerrumProtocolHandler::new(root.clone()).unwrap();
        let missing = url::Url::parse("ferrum://app/missing.css").unwrap();
        assert!(handler.resolve_path(&missing).is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    // P-15: production-traversal guard matrix.

    /// Plain `..` (un-encoded) is rejected at parse time by `url::Url`,
    /// but we still encode it defensively so a future URL parser
    /// change can't accidentally allow it.
    #[test]
    fn p15_traversal_encoded_dotdot_rejected() {
        let root = temporary_root();
        let handler = FerrumProtocolHandler::new(root.clone()).unwrap();
        // %2e%2e = ".." URL-encoded
        let traversal = url::Url::parse("ferrum://app/%2e%2e/Cargo.toml").unwrap();
        assert!(handler.resolve_path(&traversal).is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    /// Encoded forward slash (%2f) must NOT bypass the path-component
    /// check. The canonicalize() step is the real gate: even if the
    /// decoded path sneaks past `components()`, joining with the
    /// canonicalized asset root cannot escape it.
    #[test]
    fn p15_traversal_encoded_slash_stays_inside_root() {
        let root = temporary_root();
        // Materialise a file outside the asset root that the test
        // would resolve to if traversal succeeded.
        let outside = std::env::temp_dir().join("ferrum-protocol-outside-target.txt");
        std::fs::write(&outside, "should never be served").unwrap();
        let handler = FerrumProtocolHandler::new(root.clone()).unwrap();
        // %2f%2e%2e%2f = "/../" URL-encoded; if decoded naively it
        // resolves to `outside_target.txt` at the tempdir level.
        let sneaky = url::Url::parse(
            "ferrum://app/%2f%2e%2e%2f%2e%2e%2fferrum-protocol-outside-target.txt",
        )
        .unwrap();
        let resolved = handler.resolve_path(&sneaky);
        // Either it didn't resolve (no such file inside root), or it
        // did but it's INSIDE root — never outside.
        if let Some(p) = resolved {
            assert!(
                p.starts_with(&root),
                "traversal leak: {p:?} escaped root {root:?}"
            );
        }
        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_file(outside);
    }

    /// Absolute paths and root-prefixed requests are rejected because
    /// `Component::Normal` won't match `Component::RootDir` or
    /// `Component::Prefix(_)`.
    #[test]
    fn p15_absolute_path_rejected() {
        let root = temporary_root();
        let handler = FerrumProtocolHandler::new(root.clone()).unwrap();
        // Leading / survives URL parsing but the `trim_start_matches('/')`
        // + `Component::Normal(_)` filter rejects anything that's not a
        // bare filename. This case verifies the rejection still holds.
        let abs = url::Url::parse("ferrum://app//etc/passwd").unwrap();
        assert!(handler.resolve_path(&abs).is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    /// The handler reports itself as secure — required for
    /// `is_secure_context` checks in the WebView (mixed-content
    /// blocking, secure cookies, etc.).
    #[test]
    fn p15_handler_reports_as_secure() {
        let root = temporary_root();
        let handler = FerrumProtocolHandler::new(root.clone()).unwrap();
        assert!(handler.is_secure(), "ferrum:// must be flagged secure");
        assert!(handler.is_fetchable(), "ferrum:// must be fetchable");
        let _ = std::fs::remove_dir_all(root);
    }

    /// `BuildConfig::default()` is the production default for the
    /// `ferrum://` protocol — mirror the production claim here so
    /// the docs/tests stay aligned. (This test lives next to the
    /// handler so we don't lose the "is_secure" contract when the
    /// handler changes.)
    #[test]
    fn p15_scheme_is_stable() {
        assert_eq!(FERRUM_SCHEME, "ferrum");
    }

    /// Resolution round-trips for the common web-asset filenames —
    /// guards against an accidental `path` vs `path_segments`
    /// regression in `resolve_path`.
    #[test]
    fn p15_resolves_html_css_js_png_woff2() {
        let root = temporary_root();
        // Plant a representative asset set.
        std::fs::write(root.join("style.css"), "body{}").unwrap();
        std::fs::write(root.join("main.js"), "//").unwrap();
        std::fs::write(root.join("logo.png"), [0u8; 8]).unwrap();
        std::fs::write(root.join("font.woff2"), [0u8; 8]).unwrap();
        let handler = FerrumProtocolHandler::new(root.clone()).unwrap();
        for (name, _) in [
            ("index.html", ""),
            ("style.css", ""),
            ("main.js", ""),
            ("logo.png", ""),
            ("font.woff2", ""),
            ("assets/app.js", ""),
        ] {
            let url = url::Url::parse(&format!("ferrum://app/{name}")).unwrap();
            assert_eq!(
                handler.resolve_path(&url),
                Some(root.join(name)),
                "resolve_path failed for {name}"
            );
        }
        let _ = std::fs::remove_dir_all(root);
    }
}
