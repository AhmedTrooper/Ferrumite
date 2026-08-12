use std::fs;
use std::path::Path;

use base64::Engine as _;
use ed25519_dalek::{Signer, SigningKey};

const BASE64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// Generate a fresh ed25519 keypair (32-byte seed + 32-byte pubkey) for
/// local testing. Private key is printed as base64 seed; public key as base64.
/// In production, keep the private key out of version control.
pub fn run_generate_key() -> Result<(), Box<dyn std::error::Error>> {
    use rand::RngCore;
    use rand::rngs::OsRng;
    let mut seed = [0u8; 32];
    OsRng.fill_bytes(&mut seed);
    let signing = SigningKey::from_bytes(&seed);
    let priv_b64 = BASE64.encode(signing.to_bytes());
    let pub_b64 = BASE64.encode(signing.verifying_key().to_bytes());
    println!("private_key_b64: {priv_b64}");
    println!("public_key_b64:  {pub_b64}");
    println!("\nAdd to ferrum.config.json:");
    println!(r#"  "updater": {{ "pubkey_b64": "{pub_b64}" }}"#);
    Ok(())
}

pub fn run_sign_update(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let mut private_key_b64: Option<String> = None;
    let mut private_key_file: Option<String> = None;
    let mut manifest_path: Option<String> = None;
    let mut output_path: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--private-key" => {
                if i + 1 >= args.len() {
                    return Err("missing value for --private-key".into());
                }
                private_key_b64 = Some(args[i + 1].clone());
                i += 2;
            }
            "--private-key-file" => {
                if i + 1 >= args.len() {
                    return Err("missing value for --private-key-file".into());
                }
                private_key_file = Some(args[i + 1].clone());
                i += 2;
            }
            "--manifest" => {
                if i + 1 >= args.len() {
                    return Err("missing value for --manifest".into());
                }
                manifest_path = Some(args[i + 1].clone());
                i += 2;
            }
            "--output" => {
                if i + 1 >= args.len() {
                    return Err("missing value for --output".into());
                }
                output_path = Some(args[i + 1].clone());
                i += 2;
            }
            "--help" | "-h" => {
                print_sign_help();
                return Ok(());
            }
            other => {
                // Positional fallback: first non-flag is manifest path
                if manifest_path.is_none() && !other.starts_with('-') {
                    manifest_path = Some(other.to_string());
                    i += 1;
                } else {
                    return Err(format!("unknown argument for sign-update: {other}").into());
                }
            }
        }
    }

    let manifest_path = manifest_path
        .ok_or("missing --manifest <path> (JSON update manifest without signature fields)")?;

    // Resolve private key: --private-key takes precedence, then file, then env
    let priv_b64 = if let Some(k) = private_key_b64 {
        k
    } else if let Some(f) = private_key_file {
        fs::read_to_string(&f)
            .map_err(|e| format!("failed to read private key file {}: {e}", f))?
            .trim()
            .to_string()
    } else if let Ok(env_k) = std::env::var("FERRUMITE_UPDATE_PRIVATE_KEY") {
        env_k.trim().to_string()
    } else {
        return Err(
            "missing private key: provide --private-key <base64>, --private-key-file <path>, or FERRUMITE_UPDATE_PRIVATE_KEY env".into(),
        );
    };

    let key_bytes = BASE64
        .decode(priv_b64.trim())
        .map_err(|e| format!("private key base64 decode failed: {e}"))?;
    if key_bytes.len() != 32 {
        return Err(format!(
            "private key must be 32-byte seed (got {} bytes)",
            key_bytes.len()
        )
        .into());
    }
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&key_bytes);
    let signing = SigningKey::from_bytes(&arr);

    let content = fs::read_to_string(&manifest_path)
        .map_err(|e| format!("failed to read manifest {}: {e}", manifest_path))?;

    // Parse as generic JSON first to allow manifests that already contain
    // signature fields — we strip them before canonicalization.
    let mut manifest: ferrum_updater::manifest::UpdateManifest =
        serde_json::from_str(&content).map_err(|e| format!("manifest JSON parse failed: {e}"))?;

    // Strip signature fields before canonical serialization (verifier does same).
    manifest.signature_b64 = String::new();
    manifest.signature_algo = String::new();

    let pre_image = ferrum_updater::verify::canonical_serialization(&manifest);
    let sig = signing.sign(&pre_image);
    let sig_b64 = BASE64.encode(sig.to_bytes());

    manifest.signature_b64 = sig_b64.clone();
    manifest.signature_algo = "ed25519".to_string();

    let out_path = output_path.unwrap_or(manifest_path.clone());
    let out_json = serde_json::to_string_pretty(&manifest)
        .map_err(|e| format!("failed to serialize signed manifest: {e}"))?;
    fs::write(&out_path, out_json + "\n")
        .map_err(|e| format!("failed to write signed manifest to {}: {e}", out_path))?;

    // Self-verify to catch canonical mismatch before publishing
    let keyring = {
        let pub_b64 = BASE64.encode(signing.verifying_key().to_bytes());
        ferrum_updater::verify::ManifestKeyring::from_base64(&pub_b64)
            .map_err(|e| format!("failed to build keyring for self-verify: {e:?}"))?
    };
    ferrum_updater::verify::verify_manifest_signature(&manifest, &keyring)
        .map_err(|e| format!("self-verify failed (canonical mismatch): {e:?}"))?;

    println!(
        "Signed {} -> {} (ed25519, {} bytes pre-image)",
        manifest_path,
        out_path,
        pre_image.len()
    );
    println!("signature_b64: {sig_b64}");
    if !Path::new(&manifest_path).exists() {
        println!("Wrote new manifest to {}", out_path);
    }
    Ok(())
}

fn print_sign_help() {
    println!("Usage:");
    println!("  ferrumite sign-update --private-key <base64> --manifest <path> [--output <path>]");
    println!("  ferrumite sign-update --private-key-file <file> --manifest <path>");
    println!("  ferrumite generate-key");
    println!("\nSigns an UpdateManifest JSON using ed25519 canonical serialization.");
    println!("The verifier in ferrum-updater checks the same pre-image, so every");
    println!("update is rejected if the signer and verifier disagree on format.");
    println!("\nEnv alternative: FERRUMITE_UPDATE_PRIVATE_KEY=<base64>");
}
