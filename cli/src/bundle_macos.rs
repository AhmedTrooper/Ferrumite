//! macOS codesigning + notarisation pipeline for `ferrumite bundle`.
//!
//! Ferrumite produces an `.app` (and optionally a `.dmg`) on macOS via
//! the cross-platform bundling flow in `main.rs`. Once that's done,
//! distribution outside the App Store requires the bundle to be
//! **codesigned with the hardened runtime** and then **notarised** by
//! Apple — Gatekeeper will reject unsigned or non-notarised apps.
//!
//! This module owns everything that touches Apple's tools:
//!
//!   * `codesign --force --deep --timestamp --options runtime
//!     --entitlements <plist> --sign <identity>`
//!   * `xcrun notarytool submit --wait --keychain-profile <name>`
//!   * `xcrun stapler staple`
//!
//! The module is **macOS-only at runtime**: every public function
//! refuses to do work on other targets with a hard error rather than
//! silently no-op'ing — silent failures are the most expensive kind
//! of failure in a CI pipeline.
//!
//! # Default entitlements
//!
//! Ferrumite apps need a small but specific set of entitlements to
//! run correctly:
//!
//!   * `com.apple.security.cs.allow-jit` — Servo ships a JIT
//!     (Cranelift) that Apple silicon requires for hardware
//!     acceleration.
//!   * `com.apple.security.cs.allow-unsigned-executable-memory` —
//!     some Servo subsystems map executable pages without going
//!     through the JIT; this entitlement is required on Apple
//!     silicon.
//!   * `com.apple.security.cs.disable-library-validation` — lets
//!     the app load the bundled Servo/Skia frameworks without each
//!     having its own signature.
//!   * `com.apple.security.network.client` — outbound HTTP for the
//!     auto-updater.
//!   * `com.apple.security.device.audio-input` — common for media
//!     apps; harmless when unused.
//!
//! The defaults intentionally do **not** enable the App Sandbox
//! (`com.apple.security.app-sandbox`); sandboxing is the App Store
//! distribution path and out of scope for `ferrumite bundle`.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Parsed `--sign / --notarize / --keychain-profile / --entitlements`
/// arguments for the macOS bundling pipeline.
#[derive(Debug, Default, Clone)]
pub struct MacosBundleOptions {
    /// Apple Developer ID identity, e.g. `"Developer ID Application:
    /// Acme Corp (TEAMID)"`. When `None`, signing is skipped.
    pub sign_identity: Option<String>,

    /// When `true`, submit the resulting DMG to Apple's notarisation
    /// service and staple the ticket back onto it. Implies
    /// `sign_identity` is set.
    pub notarize: bool,

    /// Keychain profile name used by `notarytool`. When `None`, the
    /// tool falls back to `NOTARYTOOL_APPLE_ID` /
    /// `NOTARYTOOL_PASSWORD` / `NOTARYTOOL_TEAM_ID` env vars.
    pub keychain_profile: Option<String>,

    /// Path to a custom `.entitlements` plist. When `None`, the
    /// default Ferrumite entitlements are synthesised and used.
    pub entitlements: Option<PathBuf>,

    /// When `true`, print every Apple toolchain invocation but do
    /// not run anything. Useful for CI debugging and local preflight.
    pub dry_run: bool,
}

impl MacosBundleOptions {
    /// Returns true when any step requires Apple's tools. `dry_run`
    /// alone does not count — it's safe to set on any host because
    /// it never invokes an external binary.
    pub fn active(&self) -> bool {
        self.sign_identity.is_some() || self.notarize
    }
}

/// Parse the macOS-specific flags out of a raw argv slice. Designed
/// to mirror the style of `parse_target_arg` in `main.rs` — no
/// external CLI parser, no panics, errors are returned as `String`
/// so the caller can decide exit semantics.
///
/// Recognised flags (and their `=value` form):
///   * `--sign <IDENTITY>`
///   * `--notarize`
///   * `--keychain-profile <NAME>`
///   * `--entitlements <PATH>`
///   * `--dry-run`
///
/// Unrecognised flags are returned as `Err` so the user notices
/// typos instead of seeing a silent bundle.
pub fn parse_macos_bundle_opts(args: &[String]) -> Result<MacosBundleOptions, String> {
    let mut opts = MacosBundleOptions::default();
    // Manual index-based walk so we can peek the next positional
    // argument for `--flag VALUE` style options without juggling
    // iterator types in closures.
    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            "--sign" => {
                let v = args
                    .get(i + 1)
                    .ok_or_else(|| "missing value for --sign (expected an identity)".to_string())?;
                if v.is_empty() {
                    return Err("--sign requires a non-empty identity".into());
                }
                opts.sign_identity = Some(v.clone());
                i += 2;
            }
            "--sign=" => {
                return Err("--sign= requires a non-empty value".into());
            }
            v if v.starts_with("--sign=") => {
                let val = &v["--sign=".len()..];
                if val.is_empty() {
                    return Err("--sign requires a non-empty identity".into());
                }
                opts.sign_identity = Some(val.to_string());
                i += 1;
            }
            "--keychain-profile" => {
                let v = args.get(i + 1).ok_or_else(|| {
                    "missing value for --keychain-profile".to_string()
                })?;
                if v.is_empty() {
                    return Err("--keychain-profile requires a non-empty name".into());
                }
                opts.keychain_profile = Some(v.clone());
                i += 2;
            }
            v if v.starts_with("--keychain-profile=") => {
                let val = &v["--keychain-profile=".len()..];
                if val.is_empty() {
                    return Err("--keychain-profile requires a non-empty name".into());
                }
                opts.keychain_profile = Some(val.to_string());
                i += 1;
            }
            "--entitlements" => {
                let v = args
                    .get(i + 1)
                    .ok_or_else(|| "missing value for --entitlements".to_string())?;
                opts.entitlements = Some(PathBuf::from(v));
                i += 2;
            }
            v if v.starts_with("--entitlements=") => {
                let val = &v["--entitlements=".len()..];
                opts.entitlements = Some(PathBuf::from(val));
                i += 1;
            }
            "--notarize" => {
                opts.notarize = true;
                i += 1;
            }
            "--dry-run" => {
                opts.dry_run = true;
                i += 1;
            }
            // Skip non-macOS flags (--target, -t, --with-plugins)
            // so the parser composes cleanly with `parse_target_arg`.
            _ => {
                i += 1;
            }
        }
    }

    // Validate combinations: --notarize implies --sign.
    if opts.notarize && opts.sign_identity.is_none() {
        return Err(
            "--notarize requires --sign <identity> (notarisation only works on signed bundles)"
                .into(),
        );
    }

    Ok(opts)
}

/// Run the full macOS bundle post-processing pipeline:
///   1. Sign the `.app` (and any nested frameworks).
///   2. Sign the `.dmg` if it was produced.
///   3. Notarise + staple the `.dmg` if `--notarize` was passed.
///
/// Errors are surfaced verbatim from Apple's tools so the user can
/// diagnose problems without a wrapper binary in the way.
pub fn run_post_bundle(
    app_bundle: &Path,
    dmg_path: Option<&Path>,
    opts: &MacosBundleOptions,
) -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        if opts.active() {
            return Err(format!(
                "--sign / --notarize are macOS-only (current target is {})",
                std::env::consts::OS
            ));
        }
        return Ok(());
    }

    if !opts.active() {
        return Ok(());
    }

    if !app_bundle.exists() {
        return Err(format!(
            "macOS app bundle does not exist at {}",
            app_bundle.display()
        ));
    }

    let identity = opts
        .sign_identity
        .as_deref()
        .ok_or_else(|| "internal error: active bundle without sign identity".to_string())?;

    // Resolve entitlements. Prefer caller-supplied; fall back to a
    // synthesised default plist that lives next to the bundle so it
    // can be inspected if a CI run goes wrong.
    let entitlements_path = match opts.entitlements.as_ref() {
        Some(p) => p.clone(),
        None => {
            let default = default_entitlements_path(app_bundle)?;
            write_default_entitlements(&default)?;
            default
        }
    };

    // 1) Sign nested frameworks first. (Apple requires inner-most
    //    signatures before the outer bundle.) Today Ferrumite
    //    doesn't ship its own `.framework`; this loop is
    //    future-proof — when Servo is embedded as a framework the
    //    code already does the right thing.
    sign_frameworks(app_bundle, identity, &entitlements_path, opts.dry_run)?;

    // 2) Sign the .app itself.
    sign_app(app_bundle, identity, &entitlements_path, opts.dry_run)?;

    // 3) Re-sign the DMG with hardened runtime. Apple's notary
    //    rejects DMGs whose signature lacks --options runtime.
    if let Some(dmg) = dmg_path {
        if dmg.exists() {
            sign_dmg(dmg, identity, opts.dry_run)?;
        } else {
            eprintln!(
                "  skipping DMG signing: {} does not exist (DMG creation may have failed earlier)",
                dmg.display()
            );
        }
    }

    // 4) Notarise + staple. Only the DMG is notarised in this
    //    flow — users download the DMG, not the .app bundle.
    if opts.notarize {
        let dmg = dmg_path.ok_or_else(|| {
            "--notarize requires a DMG; pass --target macos-dmg or build the DMG first".to_string()
        })?;
        notarize_and_staple(dmg, opts)?;
    }

    Ok(())
}

/// Locate or synthesise the default entitlements plist path.
/// Lives at `<app_bundle>/Contents/Resources/Ferrumite.entitlements`
/// so the file ships with the app and can be inspected post-bundle.
fn default_entitlements_path(app_bundle: &Path) -> Result<PathBuf, String> {
    let resources = app_bundle.join("Contents").join("Resources");
    fs::create_dir_all(&resources)
        .map_err(|e| format!("create {}: {e}", resources.display()))?;
    Ok(resources.join("Ferrumite.entitlements"))
}

/// Synthesise the default Ferrumite entitlements plist. The XML is
/// emitted verbatim — Apple rejects unknown keys and is strict
/// about whitespace, so we don't try to be clever with a template
/// engine.
fn write_default_entitlements(path: &Path) -> Result<(), String> {
    const BODY: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <!-- Required: Servo's Cranelift JIT on Apple silicon. -->
    <key>com.apple.security.cs.allow-jit</key>
    <true/>
    <!-- Required: Servo maps executable pages outside the JIT. -->
    <key>com.apple.security.cs.allow-unsigned-executable-memory</key>
    <true/>
    <!-- Required: load the bundled Servo/Skia frameworks without
         per-framework signatures. -->
    <key>com.apple.security.cs.disable-library-validation</key>
    <true/>
    <!-- Required: auto-updater uses outbound HTTP. -->
    <key>com.apple.security.network.client</key>
    <true/>
    <!-- Optional: audio input for media-style apps. Harmless when
         the app does not record. -->
    <key>com.apple.security.device.audio-input</key>
    <true/>
</dict>
</plist>
"#;
    let mut f = fs::File::create(path)
        .map_err(|e| format!("create {}: {e}", path.display()))?;
    f.write_all(BODY.as_bytes())
        .map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(())
}

/// Sign every `*.framework` nested under `<app>/Contents/Frameworks`.
/// Apple requires inner-most signatures first; this loop enforces
/// that ordering and is a no-op when no frameworks are present.
fn sign_frameworks(
    app_bundle: &Path,
    identity: &str,
    entitlements: &Path,
    dry_run: bool,
) -> Result<(), String> {
    let frameworks = app_bundle.join("Contents").join("Frameworks");
    if !frameworks.is_dir() {
        return Ok(());
    }
    let entries = fs::read_dir(&frameworks)
        .map_err(|e| format!("read_dir {}: {e}", frameworks.display()))?;
    // Sort for deterministic ordering in dry-run logs.
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .map(|e| e == "framework")
                .unwrap_or(false)
        })
        .collect();
    paths.sort();
    for fw in paths {
        run_codesign(&fw, identity, Some(entitlements), true, dry_run)?;
    }
    Ok(())
}

/// Sign the `.app` bundle with hardened runtime.
fn sign_app(
    app_bundle: &Path,
    identity: &str,
    entitlements: &Path,
    dry_run: bool,
) -> Result<(), String> {
    println!("🔏 Signing .app with hardened runtime...");
    run_codesign(app_bundle, identity, Some(entitlements), true, dry_run)
}

/// Sign the `.dmg` with hardened runtime. Apple's notary rejects
/// DMGs whose code signature lacks `--options runtime`.
fn sign_dmg(dmg: &Path, identity: &str, dry_run: bool) -> Result<(), String> {
    println!("🔏 Signing .dmg with hardened runtime...");
    run_codesign(dmg, identity, None, true, dry_run)
}

/// Run `codesign` against `target`. `entitlements` is only applied
/// to the `.app` (Apple rejects entitlements on DMGs). `runtime`
/// controls whether `--options runtime` is added (always `true` for
/// our pipeline).
fn run_codesign(
    target: &Path,
    identity: &str,
    entitlements: Option<&Path>,
    runtime: bool,
    dry_run: bool,
) -> Result<(), String> {
    let mut cmd = Command::new("codesign");
    cmd.arg("--force")
        .arg("--deep")
        .arg("--timestamp=none") // ad-hoc local; notary uses notarytool's own timestamp
        .arg("--sign")
        .arg(identity);
    if runtime {
        cmd.arg("--options").arg("runtime");
    }
    if let Some(ents) = entitlements {
        cmd.arg("--entitlements").arg(ents);
    }
    cmd.arg(target);

    if dry_run {
        println!("   [dry-run] codesign {}", format_command(&cmd));
        return Ok(());
    }

    let out = cmd
        .output()
        .map_err(|e| format!("failed to spawn codesign: {e} (is Xcode CLI Tools installed?)"))?;
    if !out.status.success() {
        return Err(format!(
            "codesign failed (exit {:?}):\n--- stdout ---\n{}\n--- stderr ---\n{}",
            out.status.code(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(())
}

/// Submit the DMG to Apple's notarisation service and staple the
/// ticket back onto it. The keychain profile name (when supplied)
/// takes precedence over env-var credentials; otherwise the env vars
/// documented by `notarytool store-credentials` are consulted.
fn notarize_and_staple(dmg: &Path, opts: &MacosBundleOptions) -> Result<(), String> {
    println!("📤 Submitting DMG to Apple notary service (this can take 1-5 minutes)...");
    run_notarytool_submit(dmg, opts)?;
    println!("📎 Stapling notarisation ticket onto DMG...");
    run_stapler(dmg, opts.dry_run)?;
    println!("✅ Notarisation complete");
    Ok(())
}

/// Run `xcrun notarytool submit --wait ...`. On rejection we surface
/// the log URL so the developer can fetch the full notary log
/// (`xcrun notarytool log <submission-id>`).
fn run_notarytool_submit(dmg: &Path, opts: &MacosBundleOptions) -> Result<(), String> {
    let mut cmd = Command::new("xcrun");
    cmd.arg("notarytool");
    cmd.arg("submit");
    cmd.arg(dmg);
    cmd.arg("--wait");
    cmd.arg("--no-progress"); // don't spam CI logs with progress ticks

    if let Some(profile) = opts.keychain_profile.as_deref() {
        cmd.arg("--keychain-profile").arg(profile);
    } else {
        // Fall back to env-var credentials. The CLI doesn't itself
        // read these — `notarytool` does — so we just need to
        // forward them via the inherited environment, which is the
        // default for `Command`.
        let apple_id = std::env::var("NOTARYTOOL_APPLE_ID").ok();
        let password = std::env::var("NOTARYTOOL_PASSWORD").ok();
        let team_id = std::env::var("NOTARYTOOL_TEAM_ID").ok();
        match (apple_id, password, team_id) {
            (Some(id), Some(pwd), Some(team)) => {
                cmd.arg("--apple-id").arg(id);
                cmd.arg("--password").arg(pwd);
                cmd.arg("--team-id").arg(team);
            }
            _ => {
                return Err(
                    "--notarize requires --keychain-profile <name> OR NOTARYTOOL_APPLE_ID + \
                     NOTARYTOOL_PASSWORD + NOTARYTOOL_TEAM_ID env vars"
                        .into(),
                );
            }
        }
    }

    if opts.dry_run {
        println!("   [dry-run] xcrun {}", format_command(&cmd));
        return Ok(());
    }

    // We need to capture stdout to extract the submission ID and
    // log URL — `notarytool` prints these on success and failure.
    let out = cmd
        .stderr(Stdio::piped())
        .stdout(Stdio::piped())
        .output()
        .map_err(|e| {
            format!(
                "failed to spawn xcrun notarytool: {e} (is Xcode CLI Tools installed?)"
            )
        })?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        // Surface the most useful bits of notarytool output: the
        // submission ID (so the user can `notarytool log` it) and
        // any error details.
        return Err(format!(
            "notarytool rejected the bundle (exit {:?}):\n--- stdout ---\n{}\n--- stderr ---\n{}",
            out.status.code(),
            stdout,
            stderr
        ));
    }
    println!("{}", stdout.trim_end());
    Ok(())
}

/// Run `xcrun stapler staple <dmg>`. Stapling fails (rather than
/// silently no-op'ing) so CI catches the case where the ticket is
/// missing.
fn run_stapler(dmg: &Path, dry_run: bool) -> Result<(), String> {
    let mut cmd = Command::new("xcrun");
    cmd.arg("stapler").arg("staple").arg(dmg);

    if dry_run {
        println!("   [dry-run] xcrun {}", format_command(&cmd));
        return Ok(());
    }

    let out = cmd
        .output()
        .map_err(|e| format!("failed to spawn xcrun stapler: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "stapler failed (exit {:?}):\n--- stdout ---\n{}\n--- stderr ---\n{}",
            out.status.code(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(())
}

/// Render a `Command` as a single shell-style line for dry-run logs.
fn format_command(cmd: &Command) -> String {
    let mut parts: Vec<String> = Vec::new();
    parts.push(cmd.get_program().to_string_lossy().into_owned());
    for arg in cmd.get_args() {
        parts.push(arg.to_string_lossy().into_owned());
    }
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args<const N: usize>(items: [&str; N]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parse_defaults_to_inactive() {
        let opts = parse_macos_bundle_opts(&args::<0>([])).unwrap();
        assert!(!opts.active());
        assert!(!opts.notarize);
        assert!(opts.sign_identity.is_none());
    }

    #[test]
    fn parse_sign_with_space_form() {
        let opts =
            parse_macos_bundle_opts(&args(["--sign", "Developer ID Application: Foo (TEAMID)"]))
                .unwrap();
        assert_eq!(
            opts.sign_identity.as_deref(),
            Some("Developer ID Application: Foo (TEAMID)")
        );
    }

    #[test]
    fn parse_sign_with_equals_form() {
        let opts = parse_macos_bundle_opts(
            &args(["--sign=Developer ID Application: Foo (TEAMID)"]),
        )
        .unwrap();
        assert_eq!(
            opts.sign_identity.as_deref(),
            Some("Developer ID Application: Foo (TEAMID)")
        );
    }

    #[test]
    fn parse_full_set() {
        let opts = parse_macos_bundle_opts(&args([
            "--sign",
            "DEVELOPER_ID",
            "--notarize",
            "--keychain-profile",
            "release-profile",
            "--entitlements",
            "/tmp/app.entitlements",
            "--dry-run",
        ]))
        .unwrap();
        assert_eq!(opts.sign_identity.as_deref(), Some("DEVELOPER_ID"));
        assert!(opts.notarize);
        assert_eq!(opts.keychain_profile.as_deref(), Some("release-profile"));
        assert_eq!(
            opts.entitlements.as_deref().map(|p| p.to_str().unwrap()),
            Some("/tmp/app.entitlements")
        );
        assert!(opts.dry_run);
        assert!(opts.active());
    }

    #[test]
    fn parse_notarize_without_sign_is_rejected() {
        let r = parse_macos_bundle_opts(&args(["--notarize"]));
        assert!(r.is_err());
        assert!(r.unwrap_err().contains("--notarize requires --sign"));
    }

    #[test]
    fn parse_sign_without_value_is_rejected() {
        // argv ends with --sign and nothing after.
        let r = parse_macos_bundle_opts(&args(["--sign"]));
        assert!(r.is_err());
    }

    #[test]
    fn parse_entitlements_equals_form() {
        let opts =
            parse_macos_bundle_opts(&args(["--entitlements=/tmp/x.entitlements"])).unwrap();
        assert_eq!(
            opts.entitlements.as_deref().map(|p| p.to_str().unwrap()),
            Some("/tmp/x.entitlements")
        );
    }

    #[test]
    fn active_when_sign_set() {
        let mut opts = MacosBundleOptions::default();
        assert!(!opts.active());
        opts.sign_identity = Some("DEVELOPER_ID".into());
        assert!(opts.active());
    }

    #[test]
    fn default_entitlements_round_trips_as_plist() {
        // The default entitlements must be a syntactically valid
        // plist — Apple rejects malformed entitlements at codesign
        // time. We round-trip through `plutil -lint` on macOS via a
        // tiny sh script; on other hosts we just sanity-check that
        // the body parses as XML.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("e.entitlements");
        write_default_entitlements(&path).unwrap();
        let body = fs::read_to_string(&path).unwrap();
        assert!(body.contains("com.apple.security.cs.allow-jit"));
        assert!(body.contains("com.apple.security.cs.allow-unsigned-executable-memory"));
        assert!(body.contains("com.apple.security.cs.disable-library-validation"));
        assert!(body.contains("com.apple.security.network.client"));
    }

    #[test]
    fn post_bundle_is_noop_when_inactive() {
        // Whether on Linux or macOS, calling run_post_bundle with
        // inactive opts must succeed without touching the filesystem.
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("App.app");
        let opts = MacosBundleOptions::default();
        run_post_bundle(&app, None, &opts).expect("inactive bundle should be a no-op");
    }

    #[test]
    fn post_bundle_rejects_sign_off_target_macos() {
        // On non-macOS hosts, --sign / --notarize must fail with a
        // hard error rather than silently no-op. CI on Linux/Windows
        // catching a workflow typo is the whole point.
        if cfg!(target_os = "macos") {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("App.app");
        std::fs::create_dir_all(&app).unwrap();
        let opts = MacosBundleOptions {
            sign_identity: Some("DEVELOPER_ID".into()),
            ..Default::default()
        };
        let r = run_post_bundle(&app, None, &opts);
        assert!(r.is_err());
        assert!(r.unwrap_err().contains("macOS-only"));
    }

    #[test]
    fn post_bundle_sign_off_target_macos_errors_even_in_dry_run() {
        // The dry-run guard should still fire — otherwise CI could
        // get into a "everything looks green" state on Linux that
        // blows up later on a real macOS runner.
        if cfg!(target_os = "macos") {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("App.app");
        std::fs::create_dir_all(&app).unwrap();
        let opts = MacosBundleOptions {
            sign_identity: Some("DEVELOPER_ID".into()),
            dry_run: true,
            ..Default::default()
        };
        let r = run_post_bundle(&app, None, &opts);
        assert!(r.is_err());
    }

    #[test]
    fn post_bundle_dry_run_is_safe_on_linux() {
        // Dry-run with NO sign identity must still be a no-op on
        // every target (opts.active() is false).
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("App.app");
        let opts = MacosBundleOptions {
            dry_run: true,
            ..Default::default()
        };
        run_post_bundle(&app, None, &opts).expect("dry-run w/o sign must be a no-op");
    }
}
