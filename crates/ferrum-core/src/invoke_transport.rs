//! Internal JavaScript invoke transport contract.
//!
//! The public API is always `window.ferrum.invoke`. This module owns the
//! engine-specific wire format so a future Servo request-body or native
//! message-channel backend can replace the current query transport without
//! changing application code or duplicating validation.

pub const BRIDGE_SCHEME: &str = "http";
pub const BRIDGE_HOST: &str = "ferrum.invoke";
pub const PAYLOAD_QUERY_KEY: &str = "payload";
pub const MAX_PAYLOAD_BYTES: usize = 64 * 1024;
const MAX_ENCODED_PAYLOAD_BYTES: usize = MAX_PAYLOAD_BYTES * 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvokeTransportKind {
    QueryStringPost,
}

pub const ACTIVE_TRANSPORT: InvokeTransportKind = InvokeTransportKind::QueryStringPost;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InvokeTransportError {
    NotInvokeRequest,
    InvalidMethod,
    MissingQuery,
    MissingPayload,
    PayloadTooLarge { size: usize, cap: usize },
    DecodeFailed,
}

pub fn is_bridge_url(url: &url::Url) -> bool {
    url.scheme() == BRIDGE_SCHEME && url.host_str() == Some(BRIDGE_HOST)
}

/// Decode one intercepted Servo resource request into its JSON invoke payload.
///
/// Servo 0.3 does not expose request body bytes, so the active backend uses a
/// POST whose encoded payload is carried in the URL. Method validation is
/// still mandatory: navigations and image/script GET requests to the reserved
/// host must never become invokes.
pub fn decode_request(
    method: &http::Method,
    url: &url::Url,
) -> Result<String, InvokeTransportError> {
    if !is_bridge_url(url) {
        return Err(InvokeTransportError::NotInvokeRequest);
    }
    if method != http::Method::POST {
        return Err(InvokeTransportError::InvalidMethod);
    }
    let query = url.query().ok_or(InvokeTransportError::MissingQuery)?;
    if query.len() > MAX_ENCODED_PAYLOAD_BYTES + PAYLOAD_QUERY_KEY.len() + 1 {
        return Err(InvokeTransportError::PayloadTooLarge {
            size: query.len(),
            cap: MAX_ENCODED_PAYLOAD_BYTES,
        });
    }
    let raw = url::form_urlencoded::parse(query.as_bytes())
        .find_map(|(key, value)| (key == PAYLOAD_QUERY_KEY).then_some(value))
        .ok_or(InvokeTransportError::MissingPayload)?;
    if raw.len() > MAX_PAYLOAD_BYTES {
        return Err(InvokeTransportError::PayloadTooLarge {
            size: raw.len(),
            cap: MAX_PAYLOAD_BYTES,
        });
    }
    Ok(raw.into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(method: http::Method, url: &str) -> Result<String, InvokeTransportError> {
        decode_request(&method, &url::Url::parse(url).expect("test URL must parse"))
    }

    #[test]
    fn post_query_transport_round_trips_encoded_json() {
        let json = r#"{"id":"cb_abc","cmd":"event:emit","args":{"event":"hi"}}"#;
        let url = format!(
            "http://ferrum.invoke/?payload={}",
            urlencoding::encode(json)
        );
        assert_eq!(decode(http::Method::POST, &url), Ok(json.to_string()));
    }

    #[test]
    fn reserved_host_rejects_non_post_requests() {
        assert_eq!(
            decode(http::Method::GET, "http://ferrum.invoke/?payload=e30"),
            Err(InvokeTransportError::InvalidMethod)
        );
    }

    #[test]
    fn transport_rejects_wrong_host_and_missing_payload() {
        assert_eq!(
            decode(http::Method::POST, "http://ferrum-invoke.evil/?payload=e30"),
            Err(InvokeTransportError::NotInvokeRequest)
        );
        assert_eq!(
            decode(http::Method::POST, "http://ferrum.invoke/?other=x"),
            Err(InvokeTransportError::MissingPayload)
        );
    }

    #[test]
    fn decoded_payload_size_is_bounded() {
        let oversized = "a".repeat(MAX_PAYLOAD_BYTES + 1);
        let url = format!(
            "http://ferrum.invoke/?payload={}",
            urlencoding::encode(&oversized)
        );
        assert!(matches!(
            decode(http::Method::POST, &url),
            Err(InvokeTransportError::PayloadTooLarge { size, cap })
                if size == MAX_PAYLOAD_BYTES + 1 && cap == MAX_PAYLOAD_BYTES
        ));
    }

    #[test]
    fn payload_at_the_decoded_limit_is_accepted() {
        let payload = "a".repeat(MAX_PAYLOAD_BYTES);
        let url = format!(
            "http://ferrum.invoke/?payload={}",
            urlencoding::encode(&payload)
        );
        assert_eq!(
            decode(http::Method::POST, &url).map(|value| value.len()),
            Ok(MAX_PAYLOAD_BYTES)
        );
    }

    #[test]
    fn transport_constants_are_locked_to_the_injected_shim() {
        assert_eq!(ACTIVE_TRANSPORT, InvokeTransportKind::QueryStringPost);
        assert_eq!(BRIDGE_SCHEME, "http");
        assert_eq!(BRIDGE_HOST, "ferrum.invoke");
        assert_eq!(PAYLOAD_QUERY_KEY, "payload");
        assert_eq!(MAX_PAYLOAD_BYTES, 64 * 1024);
    }
}
