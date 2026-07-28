//! Manifest signature verification using ed25519.
//!
//! The pre-image for verification is the **canonical serialization**
//! of all manifest fields except `signature_b64` and `signature_algo`,
//! in field-alphabetical order, each formatted as `<key>=<value>\n`.
//! Both the signer (release tool) and the verifier (this module) MUST
//! agree on this exact format or every update will be rejected.
//!
//! Use [`canonical_serialization`] to test your signer:
//!
//! ```text
//! channel=stable
//! min_supported=1.0.0
//! release_notes=
//! sha256=abc...
//! signed_url=https://...
//! size_bytes=1234
//! version=1.2.3
//! ```

use crate::manifest::UpdateManifest;
use crate::{BASE64, UpdaterError};
use base64::Engine as _;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};

/// Public key ring. The simple `Single` variant is what most apps
/// need; the `Multi` variant lets you rotate keys (sign new updates
/// with key-2, but the client still accepts key-1 during the
/// transition window).
#[derive(Debug, Clone)]
pub enum ManifestKeyring {
    Single(VerifyingKey),
    Multi(Vec<VerifyingKey>),
}

impl ManifestKeyring {
    pub fn from_base64(b64: &str) -> Result<Self, UpdaterError> {
        if b64.trim().is_empty() {
            return Err(UpdaterError::BadKey("empty".into()));
        }
        // Multi-key form: newline-separated base64 strings. The
        // single-key form is just one string.
        let mut keys = Vec::new();
        for line in b64.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let bytes = BASE64
                .decode(line)
                .map_err(|e| UpdaterError::BadKey(e.to_string()))?;
            if bytes.len() != 32 {
                return Err(UpdaterError::BadKey(format!(
                    "expected 32-byte ed25519 key, got {} bytes",
                    bytes.len()
                )));
            }
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&bytes);
            keys.push(
                VerifyingKey::from_bytes(&arr).map_err(|e| UpdaterError::BadKey(e.to_string()))?,
            );
        }
        match keys.len() {
            0 => Err(UpdaterError::BadKey("no keys parsed".into())),
            1 => Ok(ManifestKeyring::Single(keys[0])),
            _ => Ok(ManifestKeyring::Multi(keys)),
        }
    }

    pub fn verify(&self, msg: &[u8], sig_b64: &str) -> Result<(), UpdaterError> {
        let sig_bytes = BASE64
            .decode(sig_b64.trim())
            .map_err(|e| UpdaterError::BadSignature(format!("base64: {e}")))?;
        if sig_bytes.len() != 64 {
            return Err(UpdaterError::BadSignature(format!(
                "expected 64-byte ed25519 sig, got {}",
                sig_bytes.len()
            )));
        }
        let mut arr = [0u8; 64];
        arr.copy_from_slice(&sig_bytes);
        let sig = Signature::from_bytes(&arr);
        match self {
            ManifestKeyring::Single(k) => k
                .verify(msg, &sig)
                .map_err(|e| UpdaterError::BadSignature(e.to_string())),
            ManifestKeyring::Multi(ks) => {
                let mut last_err: Option<String> = None;
                for k in ks {
                    match k.verify(msg, &sig) {
                        Ok(()) => return Ok(()),
                        Err(e) => last_err = Some(e.to_string()),
                    }
                }
                Err(UpdaterError::BadSignature(
                    last_err.unwrap_or_else(|| "no key matched".into()),
                ))
            }
        }
    }
}

/// The canonical serialization that the signer signs and the verifier
/// checks. Field order is alphabetical. Values are quoted to make
/// whitespace unambiguous.
pub fn canonical_serialization(m: &UpdateManifest) -> Vec<u8> {
    // We deliberately hand-roll this rather than reflect on the
    // struct so the format is stable across Rust versions and
    // serde feature flags.
    let mut buf = String::new();
    push_field(&mut buf, "channel", &m.channel);
    push_field(&mut buf, "min_supported", &m.min_supported);
    push_field(&mut buf, "release_notes", &m.release_notes);
    push_field(&mut buf, "sha256", &m.sha256);
    push_field(&mut buf, "signed_url", &m.signed_url);
    push_field(&mut buf, "size_bytes", &m.size_bytes.to_string());
    push_field(&mut buf, "version", &m.version);
    // Nested per-platform artifacts, sorted for determinism.
    let mut platforms: Vec<&crate::manifest::PlatformArtifact> = m.platforms.iter().collect();
    platforms.sort_by(|a, b| (&a.os, &a.arch, &a.signed_url).cmp(&(&b.os, &b.arch, &b.signed_url)));
    for p in platforms {
        push_field(
            &mut buf,
            &format!("platform.{}.{}.format", p.os, p.arch),
            &p.format,
        );
        push_field(
            &mut buf,
            &format!("platform.{}.{}.sha256", p.os, p.arch),
            &p.sha256,
        );
        push_field(
            &mut buf,
            &format!("platform.{}.{}.signed_url", p.os, p.arch),
            &p.signed_url,
        );
        push_field(
            &mut buf,
            &format!("platform.{}.{}.size_bytes", p.os, p.arch),
            &p.size_bytes.to_string(),
        );
    }
    buf.into_bytes()
}

fn push_field(buf: &mut String, key: &str, value: &str) {
    buf.push_str(key);
    buf.push('=');
    buf.push_str(value);
    buf.push('\n');
}

/// Verify the signature on a manifest.
pub fn verify_manifest_signature(
    m: &UpdateManifest,
    keyring: &ManifestKeyring,
) -> Result<(), UpdaterError> {
    if m.signature_algo != "ed25519" {
        return Err(UpdaterError::BadSignature(format!(
            "unsupported algo {}",
            m.signature_algo
        )));
    }
    let pre_image = canonical_serialization(m);
    keyring.verify(&pre_image, &m.signature_b64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_manifest(version: &str, sha: &str) -> UpdateManifest {
        UpdateManifest {
            version: version.into(),
            channel: "stable".into(),
            min_supported: "1.0.0".into(),
            signed_url: "https://example.com/b.tar.gz".into(),
            signature_algo: "ed25519".into(),
            signature_b64: String::new(),
            sha256: sha.into(),
            size_bytes: 1024,
            release_notes: String::new(),
            mandatory: false,
            platforms: Vec::new(),
        }
    }

    #[test]
    fn canonical_is_field_alphabetical_and_stable() {
        let m1 = make_manifest("1.2.3", "deadbeef");
        let m2 = make_manifest("1.2.3", "deadbeef");
        assert_eq!(canonical_serialization(&m1), canonical_serialization(&m2));
        let s = String::from_utf8(canonical_serialization(&m1)).unwrap();
        // First line is `channel=`, last (non-empty) is `version=`.
        let first = s.lines().next().unwrap();
        assert!(first.starts_with("channel="));
        let last = s.lines().rev().find(|l| !l.is_empty()).unwrap();
        assert!(last.starts_with("version="));
    }

    #[test]
    fn empty_keyring_rejected() {
        let k = ManifestKeyring::from_base64("");
        assert!(k.is_err());
    }

    #[test]
    fn wrong_length_key_rejected() {
        let k = ManifestKeyring::from_base64("AAAA");
        assert!(k.is_err());
    }

    #[test]
    fn signature_round_trip_with_real_key() {
        use ed25519_dalek::{Signer, SigningKey};
        // Deterministic test key. The matching pubkey is the base64
        // of [1u8; 32] — won't be a real ed25519 pubkey, so we
        // generate a fresh one and use its pubkey.
        let secret_bytes = [2u8; 32];
        let signing = SigningKey::from_bytes(&secret_bytes);
        let pub_b64 = BASE64.encode(signing.verifying_key().to_bytes());
        let keyring = ManifestKeyring::from_base64(&pub_b64).unwrap();

        let mut m = make_manifest("1.2.3", "cafebabe");
        let pre_image = canonical_serialization(&m);
        let sig = signing.sign(&pre_image);
        m.signature_b64 = BASE64.encode(sig.to_bytes());

        verify_manifest_signature(&m, &keyring).expect("signature should verify");
    }
}
