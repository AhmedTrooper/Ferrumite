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
}
