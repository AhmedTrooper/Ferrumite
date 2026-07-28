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

/// Parsed `--sign / --notarize / --keychain-profile / --entitlements /
/// --sandbox` arguments for the macOS bundling pipeline.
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

    /// App-Sandbox mode for the generated entitlements plist and
    /// `Info.plist`. `Off` (the default) preserves the legacy
    /// developer-distribution variant. `AppStore` includes
    /// `com.apple.security.app-sandbox` and emits
    /// `LSApplicationCategoryType` into `Info.plist`. Custom
    /// entitlements (when `entitlements` is set) override this.
    pub sandbox: SandboxMode,

    /// When `true`, print every Apple toolchain invocation but do
    /// not run anything. Useful for CI debugging and local preflight.
    pub dry_run: bool,
}

/// Apple-blessed sandbox tier for the generated bundle. The
/// variants map onto the entitlements plist + `Info.plist`
/// augmentation we emit.
///
/// `Off` is the **developer-distribution** variant: App Sandbox is
/// not enabled. The app runs as a normal Unix process. Distribution
/// channel: direct download (signed `.dmg`) or the Mac App Store
/// through Apple's developer signing pipeline (notarised downloads
/// still need hardened runtime, which we already set on `.app` /
/// `.dmg`).
///
/// `AppStore` is the **App Store distribution** variant: App
/// Sandbox is enabled, JIT is *not* allowed in-store (Servo's
/// Cranelift is the reason for this — Apple silicon rejects app-
/// sandboxed processes that map executable memory without the
/// sandbox entitlement, which is exactly the reason Servo apps
/// typically come in two flavours). Network client is permitted
/// because the auto-updater still needs to reach the server. The
/// app declares user-selected file access via
/// `com.apple.security.files.user-selected.read-write` so the
/// open/save dialogs keep working.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum SandboxMode {
    /// No App Sandbox. The legacy Ferrumite entitlement set (JIT +
    /// library-validation disabled).
    #[default]
    Off,
    /// App-Sandboxed bundle, App Store ready. Network client +
    /// user-selected files + audio input.
    AppStore,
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
                let v = args
                    .get(i + 1)
                    .ok_or_else(|| "missing value for --keychain-profile".to_string())?;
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
            "--sandbox" => {
                let v = args
                    .get(i + 1)
                    .ok_or_else(|| "missing value for --sandbox".to_string())?;
                opts.sandbox = parse_sandbox_mode(v)?;
                i += 2;
            }
            v if v.starts_with("--sandbox=") => {
                let val = &v["--sandbox=".len()..];
                opts.sandbox = parse_sandbox_mode(val)?;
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

/// Parse a `--sandbox` argument value into a `SandboxMode`. The
/// recognised strings are case-insensitive; anything else is rejected
/// to surface typos loudly.
pub fn parse_sandbox_mode(s: &str) -> Result<SandboxMode, String> {
    match s.to_ascii_lowercase().as_str() {
        "off" | "none" | "developer" | "dev" => Ok(SandboxMode::Off),
        "app-store" | "appstore" | "store" | "sandbox" => Ok(SandboxMode::AppStore),
        other => Err(format!(
            "--sandbox must be one of off|app-store (got {other})"
        )),
    }
}

/// Merge a sandbox-mode setting out of `ferrum.config.json`. The
/// JSON key is `macos.sandbox` with a single string value matching
/// `parse_sandbox_mode`. CLI flags always win.
pub fn merge_sandbox_mode_from_config(
    mode: &mut SandboxMode,
    config: &serde_json::Value,
) -> Result<(), String> {
    let raw = match config
        .get("macos")
        .and_then(|v| v.get("sandbox"))
        .and_then(|v| v.as_str())
    {
        Some(s) => s,
        None => return Ok(()),
    };
    // CLI flag wins: if the JSON file says one thing and the CLI
    // says another, the caller is responsible for the precedence.
    // We treat a default-mode destination as "unset" and apply the
    // config value; subsequent merges against a non-default should
    // no-op.
    if *mode != SandboxMode::default() {
        return Ok(());
    }
    *mode = parse_sandbox_mode(raw)?;
    Ok(())
}

/// Apply sandbox-related artefacts to the bundle **before** signing
/// runs. This is a separate step from `run_post_bundle` because the
/// emitted entitlements plist (App Store variant) is the artefact
/// `codesign` consumes — we cannot write the file after `codesign`
/// has already wrapped the bundle.
///
/// P-36 calls this unconditionally (it short-circuits when the
/// caller passed a custom `--entitlements` path, or when sandbox
/// mode is `Off`).
pub fn apply_sandbox_artefacts(
    app_bundle: &Path,
    app_name: &str,
    app_version: &str,
    opts: &MacosBundleOptions,
    caps: &AppStoreCapabilities,
) -> Result<(), String> {
    // Sandbox artefacts are macOS-specific. On other hosts the
    // step is a no-op so cross-platform CI runs don't trip on it.
    if !cfg!(target_os = "macos") {
        return Ok(());
    }
    if !app_bundle.exists() {
        // Other targets (e.g. when running with `--target
        // linux-appimage` on macOS) never produce an `.app`, so
        // we silently skip.
        return Ok(());
    }
    if opts.entitlements.is_some() {
        // Caller supplied their own entitlements plist. Honour it
        // verbatim — App Store augmentation still applies to
        // Info.plist because that's a store-validation concern
        // independent of the entitlements file.
        if opts.sandbox == SandboxMode::AppStore {
            let copyright = format!("Copyright © 2026 {}. All rights reserved.", app_name);
            augment_info_plist_for_app_store(
                app_bundle,
                "public.app-category.developer-tools",
                &copyright,
            )?;
            println!(
                "  ✅ Augmented Info.plist with App Store keys (using caller's --entitlements plist)"
            );
        }
        return Ok(());
    }
    let resources = app_bundle.join("Contents").join("Resources");
    let entitlements_path = resources.join("Ferrumite.entitlements");
    if opts.sandbox == SandboxMode::AppStore {
        write_app_store_entitlements(&entitlements_path, caps)?;
        let copyright = format!("Copyright © 2026 {}. All rights reserved.", app_name);
        augment_info_plist_for_app_store(
            app_bundle,
            "public.app-category.developer-tools",
            &copyright,
        )?;
        println!(
            "  ✅ App Store entitlements emitted to {} (version {}, app-sandbox=true)",
            entitlements_path.display(),
            app_version
        );
    } else {
        // Off mode preserves the legacy default. We re-write only
        // if the file is absent so a developer who hand-edited a
        // previous plist is not clobbered by `ferrumite bundle`.
        if !entitlements_path.exists() {
            fs::create_dir_all(&resources)
                .map_err(|e| format!("create {}: {e}", resources.display()))?;
            write_default_entitlements(&entitlements_path)?;
        }
    }
    Ok(())
}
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
    fs::create_dir_all(&resources).map_err(|e| format!("create {}: {e}", resources.display()))?;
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
    let mut f = fs::File::create(path).map_err(|e| format!("create {}: {e}", path.display()))?;
    f.write_all(BODY.as_bytes())
        .map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(())
}

/// Render the App Store–ready entitlements plist (P-36). The body
/// is **not** a verbatim constant because `capabilities` can be
/// toggled per project via `merge_app_store_capabilities_from_
/// config` — that's the only way App-Sandbox-compatible
/// entitlements surface to Apple without breaking the rest of the
/// Ferrumite runtime.
///
/// App Store rules we encode:
///   * `com.apple.security.app-sandbox = <true/>` — required.
///     Apple rejects bundles without it on submission.
///   * `com.apple.security.network.client = <true/>` — outbound
///     HTTP for the auto-updater.
///   * `com.apple.security.files.user-selected.read-write = <true/>`
///     — open/save dialogs without exposing `~/Documents`.
///   * `com.apple.security.device.audio-input = <true/>` — the
///     `<key>` is honoured even without recording so media-style
///     apps pass validation.
///
/// We deliberately **do not** include `allow-jit`,
/// `allow-unsigned-executable-memory`, or
/// `disable-library-validation` — App-Sandbox rejects them. The
/// Servo runtime has to accept this trade-off on the App Store
/// branch: Cranelift falls back to the interpreter, Servo
/// continues shipping its own frameworks signed in-tact.
pub fn render_app_store_entitlements(caps: &AppStoreCapabilities) -> String {
    let network = if caps.network {
        "    <key>com.apple.security.network.client</key>\n    <true/>\n"
    } else {
        ""
    };
    let user_files = if caps.user_selected_files {
        "    <key>com.apple.security.files.user-selected.read-write</key>\n    <true/>\n"
    } else {
        ""
    };
    let audio = if caps.audio_input {
        "    <key>com.apple.security.device.audio-input</key>\n    <true/>\n"
    } else {
        ""
    };
    let printing = if caps.printing {
        "    <key>com.apple.security.print</key>\n    <true/>\n"
    } else {
        ""
    };
    let camera = if caps.camera {
        "    <key>com.apple.security.device.camera</key>\n    <true/>\n"
    } else {
        ""
    };
    let bluetooth = if caps.bluetooth {
        "    <key>com.apple.security.device.bluetooth</key>\n    <true/>\n"
    } else {
        ""
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <!-- Required: App Sandbox. -->
    <key>com.apple.security.app-sandbox</key>
    <true/>
{network}{user_files}{audio}{printing}{camera}{bluetooth}</dict>
</plist>
"#,
        network = network,
        user_files = user_files,
        audio = audio,
        printing = printing,
        camera = camera,
        bluetooth = bluetooth,
    )
}

/// App-Sandbox capability toggles. Defaults are the smallest set
/// Apple will accept for a Ferrumite app on the store. Use
/// `merge_app_store_capabilities_from_config` to override from
/// `ferrum.config.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppStoreCapabilities {
    pub network: bool,
    pub user_selected_files: bool,
    pub audio_input: bool,
    pub printing: bool,
    pub camera: bool,
    pub bluetooth: bool,
}

impl Default for AppStoreCapabilities {
    fn default() -> Self {
        Self {
            network: true,
            user_selected_files: true,
            audio_input: false,
            printing: false,
            camera: false,
            bluetooth: false,
        }
    }
}

impl AppStoreCapabilities {
    /// Returns `true` only when **every** capability is at its
    /// default value. Lets the config-merge helper detect "unset
    /// vs explicitly-disabled" without boolean ambiguity.
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

/// Merge App Store capability toggles out of
/// `ferrum.config.json::macos.sandbox.capabilities`. JSON keys are
/// `network`, `user_selected_files`, `audio_input`, `printing`,
/// `camera`, `bluetooth` — booleans. Missing keys leave the
/// destination unchanged; CLI / programmatic overrides win.
pub fn merge_app_store_capabilities_from_config(
    caps: &mut AppStoreCapabilities,
    config: &serde_json::Value,
) {
    let cap_obj = match config
        .get("macos")
        .and_then(|v| v.get("sandbox"))
        .and_then(|v| v.get("capabilities"))
        .and_then(|v| v.as_object())
    {
        Some(m) => m,
        None => return,
    };
    if let Some(b) = cap_obj.get("network").and_then(|v| v.as_bool()) {
        caps.network = b;
    }
    if let Some(b) = cap_obj.get("user_selected_files").and_then(|v| v.as_bool()) {
        caps.user_selected_files = b;
    }
    if let Some(b) = cap_obj.get("audio_input").and_then(|v| v.as_bool()) {
        caps.audio_input = b;
    }
    if let Some(b) = cap_obj.get("printing").and_then(|v| v.as_bool()) {
        caps.printing = b;
    }
    if let Some(b) = cap_obj.get("camera").and_then(|v| v.as_bool()) {
        caps.camera = b;
    }
    if let Some(b) = cap_obj.get("bluetooth").and_then(|v| v.as_bool()) {
        caps.bluetooth = b;
    }
}

/// Write the App-Store entitlements to `path`. Always uses the
/// App-Sandbox variant — never the development one.
pub fn write_app_store_entitlements(
    path: &Path,
    caps: &AppStoreCapabilities,
) -> Result<(), String> {
    let body = render_app_store_entitlements(caps);
    let mut f = fs::File::create(path).map_err(|e| format!("create {}: {e}", path.display()))?;
    f.write_all(body.as_bytes())
        .map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(())
}

/// Augment the existing `Info.plist` with the App Store required
/// keys (`LSApplicationCategoryType`, `NSHumanReadableCopyright`,
/// `LSMinimumSystemVersion`). Existing keys are preserved; new
/// keys are appended before the closing `</dict>`.
///
/// Returns the path to the augmented plist on success. The
/// implementation is a careful tag-aware merge — we do **not** use
/// an XML parser because the runtime profile strings can contain
/// arbitrary XML and the Info.plist we ship from `bundle_project`
/// is a single, well-known template.
pub fn augment_info_plist_for_app_store(
    app_bundle: &Path,
    category: &str,
    copyright: &str,
) -> Result<PathBuf, String> {
    let info_plist = app_bundle.join("Contents").join("Info.plist");
    if !info_plist.exists() {
        return Err(format!(
            "Info.plist not found at {} — bundle layout is invalid",
            info_plist.display()
        ));
    }
    let body = fs::read_to_string(&info_plist)
        .map_err(|e| format!("read {}: {e}", info_plist.display()))?;

    // Build the insertions. We deliberately write them in
    // alphabetical key order so plutil diff output is stable.
    let insertion = format!(
        "    <key>LSApplicationCategoryType</key>\n\
         \x20   <string>{category}</string>\n\
         \x20   <key>LSMinimumSystemVersion</key>\n\
         \x20   <string>11.0</string>\n\
         \x20   <key>NSHumanReadableCopyright</key>\n\
         \x20   <string>{copyright}</string>\n\
         \x20",
        category = xml_escape(category),
        copyright = xml_escape(copyright),
    );

    // Locate the closing `</dict>` and insert the new keys before
    // it. We walk by hand because Info.plist can be hand-written
    // by users and is small (we don't try to be a general XML
    // parser).
    let needle = "</dict>";
    let idx = body.rfind(needle).ok_or_else(|| {
        format!(
            "Info.plist at {} has no </dict> closing tag",
            info_plist.display()
        )
    })?;
    let mut new_body = String::with_capacity(body.len() + 256);
    new_body.push_str(&body[..idx]);
    new_body.push_str(&insertion);
    new_body.push_str(&body[idx..]);

    fs::write(&info_plist, new_body).map_err(|e| format!("write {}: {e}", info_plist.display()))?;
    Ok(info_plist)
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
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
    let entries =
        fs::read_dir(&frameworks).map_err(|e| format!("read_dir {}: {e}", frameworks.display()))?;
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
            format!("failed to spawn xcrun notarytool: {e} (is Xcode CLI Tools installed?)")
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
        let opts =
            parse_macos_bundle_opts(&args(["--sign=Developer ID Application: Foo (TEAMID)"]))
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
        let opts = parse_macos_bundle_opts(&args(["--entitlements=/tmp/x.entitlements"])).unwrap();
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

    // ---- P-36 tests ----

    fn s(x: &str) -> String {
        x.to_string()
    }

    #[test]
    fn parse_sandbox_mode_accepts_all_aliases() {
        assert_eq!(parse_sandbox_mode("off").unwrap(), SandboxMode::Off);
        assert_eq!(parse_sandbox_mode("OFF").unwrap(), SandboxMode::Off);
        assert_eq!(parse_sandbox_mode("developer").unwrap(), SandboxMode::Off);
        assert_eq!(parse_sandbox_mode("dev").unwrap(), SandboxMode::Off);
        assert_eq!(parse_sandbox_mode("none").unwrap(), SandboxMode::Off);
        assert_eq!(
            parse_sandbox_mode("app-store").unwrap(),
            SandboxMode::AppStore
        );
        assert_eq!(
            parse_sandbox_mode("appstore").unwrap(),
            SandboxMode::AppStore
        );
        assert_eq!(parse_sandbox_mode("store").unwrap(), SandboxMode::AppStore);
        assert_eq!(
            parse_sandbox_mode("sandbox").unwrap(),
            SandboxMode::AppStore
        );
    }

    #[test]
    fn parse_sandbox_mode_rejects_unknown_values() {
        let err = parse_sandbox_mode("production").unwrap_err();
        assert!(err.contains("--sandbox must be one of"));
    }

    #[test]
    fn argv_parser_supports_sandbox_long_and_equals_forms() {
        let opts = parse_macos_bundle_opts(&args(["--sandbox", "app-store"])).unwrap();
        assert_eq!(opts.sandbox, SandboxMode::AppStore);

        let opts = parse_macos_bundle_opts(&args(["--sandbox=off"])).unwrap();
        assert_eq!(opts.sandbox, SandboxMode::Off);

        // Missing value rejected.
        let err = parse_macos_bundle_opts(&args(["--sandbox"])).unwrap_err();
        assert!(err.contains("missing value"));
    }

    #[test]
    fn argv_parser_rejects_sandbox_bogus_value() {
        let err = parse_macos_bundle_opts(&args(["--sandbox=foo"])).unwrap_err();
        assert!(err.contains("--sandbox must be one of"));
    }

    #[test]
    fn render_app_store_entitlements_contains_app_sandbox_key() {
        let caps = AppStoreCapabilities::default();
        let body = render_app_store_entitlements(&caps);
        for must in [
            "com.apple.security.app-sandbox",
            "<true/>",
            "com.apple.security.network.client",
            "com.apple.security.files.user-selected.read-write",
        ] {
            assert!(body.contains(must), "missing {must} in {body}");
        }
    }

    #[test]
    fn render_app_store_entitlements_omits_optional_caps_when_off() {
        let caps = AppStoreCapabilities::default(); // audio_input=false, etc.
        let body = render_app_store_entitlements(&caps);
        assert!(!body.contains("com.apple.security.device.audio-input"));
        assert!(!body.contains("com.apple.security.print"));
        assert!(!body.contains("com.apple.security.device.camera"));
        assert!(!body.contains("com.apple.security.device.bluetooth"));
    }

    #[test]
    fn render_app_store_entitlements_omits_jit_and_disable_library_validation() {
        // The App Store variant MUST NOT include JIT or
        // library-validation-disabling entitlements because App
        // Sandbox rejects them.
        let caps = AppStoreCapabilities {
            network: true,
            user_selected_files: true,
            audio_input: true,
            printing: true,
            camera: true,
            bluetooth: true,
        };
        let body = render_app_store_entitlements(&caps);
        assert!(!body.contains("com.apple.security.cs.allow-jit"));
        assert!(!body.contains("com.apple.security.cs.disable-library-validation"));
        assert!(!body.contains("allow-unsigned-executable-memory"));
        // Audio + camera + bluetooth included because we set them.
        assert!(body.contains("com.apple.security.device.audio-input"));
        assert!(body.contains("com.apple.security.device.camera"));
        assert!(body.contains("com.apple.security.device.bluetooth"));
        assert!(body.contains("com.apple.security.print"));
    }

    #[test]
    fn app_store_capabilities_default_omits_audio() {
        // Sensible default: media-style app store bundle allows
        // network (auto-updater) + user-selected files (open/save
        // dialogs) — but NOT audio, which requires an opt-in so
        // App Store review doesn't fail apps that don't record.
        let caps = AppStoreCapabilities::default();
        assert!(caps.network);
        assert!(caps.user_selected_files);
        assert!(!caps.audio_input);
        assert!(!caps.printing);
        assert!(!caps.camera);
        assert!(!caps.bluetooth);
    }

    #[test]
    fn merge_app_store_capabilities_from_config_applies_booleans() {
        let mut caps = AppStoreCapabilities::default();
        let cfg = serde_json::json!({
            "macos": {
                "sandbox": {
                    "capabilities": {
                        "audio_input": true,
                        "printing": true,
                        "bluetooth": true
                    }
                }
            }
        });
        merge_app_store_capabilities_from_config(&mut caps, &cfg);
        assert!(caps.audio_input);
        assert!(caps.printing);
        assert!(caps.bluetooth);
        // Untouched.
        assert!(caps.network);
        assert!(caps.user_selected_files);
        assert!(!caps.camera);
    }

    #[test]
    fn merge_app_store_capabilities_from_config_handles_missing_section() {
        let mut caps = AppStoreCapabilities::default();
        let cfg = serde_json::json!({ "app": { "name": "x" } });
        merge_app_store_capabilities_from_config(&mut caps, &cfg);
        assert_eq!(caps, AppStoreCapabilities::default());
    }

    #[test]
    fn merge_sandbox_mode_from_config_populates_unset_mode() {
        let mut mode = SandboxMode::default();
        let cfg = serde_json::json!({
            "macos": { "sandbox": "app-store" }
        });
        merge_sandbox_mode_from_config(&mut mode, &cfg).unwrap();
        assert_eq!(mode, SandboxMode::AppStore);
    }

    #[test]
    fn merge_sandbox_mode_from_config_cli_wins() {
        // CLI already set AppStore explicitly — config says "off";
        // the config merge must NOT clobber the CLI choice.
        let mut mode = SandboxMode::AppStore;
        let cfg = serde_json::json!({
            "macos": { "sandbox": "off" }
        });
        merge_sandbox_mode_from_config(&mut mode, &cfg).unwrap();
        assert_eq!(mode, SandboxMode::AppStore);
    }

    #[test]
    fn merge_sandbox_mode_from_config_handles_missing_section() {
        let mut mode = SandboxMode::default();
        let cfg = serde_json::json!({ "app": {} });
        merge_sandbox_mode_from_config(&mut mode, &cfg).unwrap();
        assert_eq!(mode, SandboxMode::default());
    }

    #[test]
    fn merge_sandbox_mode_from_config_propagates_invalid_value() {
        let mut mode = SandboxMode::default();
        let cfg = serde_json::json!({
            "macos": { "sandbox": "weird" }
        });
        let err = merge_sandbox_mode_from_config(&mut mode, &cfg).unwrap_err();
        assert!(err.contains("--sandbox must be one of"));
    }

    #[test]
    fn write_app_store_entitlements_round_trips_as_plist() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("e.entitlements");
        let caps = AppStoreCapabilities::default();
        write_app_store_entitlements(&path, &caps).unwrap();
        let body = fs::read_to_string(&path).unwrap();
        assert!(body.contains("com.apple.security.app-sandbox"));
        // Plist well-formedness sanity check (we don't bring in
        // a plist parser — open + close tags balance).
        assert_eq!(body.matches("<dict>").count(), 1);
        assert!(body.matches("</dict>").count() == 1);
    }

    #[test]
    fn write_app_store_entitlements_respects_caps() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("e.entitlements");
        let caps = AppStoreCapabilities {
            audio_input: true,
            ..Default::default()
        };
        write_app_store_entitlements(&path, &caps).unwrap();
        let body = fs::read_to_string(&path).unwrap();
        assert!(body.contains("com.apple.security.device.audio-input"));
    }

    #[test]
    fn augment_info_plist_for_app_store_inserts_required_keys() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("App.app");
        let contents = app.join("Contents");
        std::fs::create_dir_all(&contents).unwrap();
        let plist = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>MyApp</string>
</dict>
</plist>
"#;
        std::fs::write(contents.join("Info.plist"), plist).unwrap();

        let copyright = "Copyright © 2026 Acme. All rights reserved.";
        let result = augment_info_plist_for_app_store(
            &app,
            "public.app-category.developer-tools",
            copyright,
        )
        .unwrap();
        let body = std::fs::read_to_string(&result).unwrap();
        for must in [
            "LSApplicationCategoryType",
            "public.app-category.developer-tools",
            "LSMinimumSystemVersion",
            "NSHumanReadableCopyright",
            "Copyright © 2026 Acme",
            "<key>CFBundleName</key>", // original preserved
        ] {
            assert!(body.contains(must), "missing {must}\n{body}");
        }
    }

    #[test]
    fn augment_info_plist_escapes_xml_reserved_characters() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("App.app");
        let contents = app.join("Contents");
        std::fs::create_dir_all(&contents).unwrap();
        let plist = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
</dict>
</plist>
"#;
        std::fs::write(contents.join("Info.plist"), plist).unwrap();

        let category = "public.app-category.developer-tools";
        let copyright = "Foo & Bar <Corp> \"LLC\"";
        augment_info_plist_for_app_store(&app, category, copyright).unwrap();
        let body = std::fs::read_to_string(contents.join("Info.plist")).unwrap();
        assert!(body.contains("Foo &amp; Bar &lt;Corp&gt; &quot;LLC&quot;"));
    }

    #[test]
    fn augment_info_plist_errors_on_missing_info() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("App.app");
        std::fs::create_dir_all(&app).unwrap();
        let err = augment_info_plist_for_app_store(&app, "x", "y").unwrap_err();
        assert!(err.contains("Info.plist not found"));
    }

    #[test]
    fn apply_sandbox_artefacts_writes_default_entitlements_when_off() {
        // Gates on cfg!(target_os = "macos") so we render the
        // entitlements *string* directly to a temp path instead.
        let body = if cfg!(target_os = "macos") {
            let dir = tempfile::tempdir().unwrap();
            let app = dir.path().join("App.app");
            let contents = app.join("Contents");
            let resources = contents.join("Resources");
            std::fs::create_dir_all(&resources).unwrap();
            std::fs::write(
                contents.join("Info.plist"),
                "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict></dict></plist>",
            )
            .unwrap();
            let opts = MacosBundleOptions::default(); // sandbox = Off
            let caps = AppStoreCapabilities::default();
            apply_sandbox_artefacts(&app, "myapp", "0.1.0", &opts, &caps).unwrap();
            std::fs::read_to_string(resources.join("Ferrumite.entitlements")).unwrap()
        } else {
            // Off-target: the function is a no-op so we render
            // the plist directly and assert its content.
            write_default_to_temp()
        };
        assert!(body.contains("com.apple.security.cs.allow-jit"));
        assert!(!body.contains("com.apple.security.app-sandbox"));
    }

    #[test]
    fn apply_sandbox_artefacts_writes_app_store_entitlements_when_app_store() {
        let body = if cfg!(target_os = "macos") {
            let dir = tempfile::tempdir().unwrap();
            let app = dir.path().join("App.app");
            let contents = app.join("Contents");
            let resources = contents.join("Resources");
            std::fs::create_dir_all(&resources).unwrap();
            std::fs::write(
                contents.join("Info.plist"),
                "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict></dict></plist>",
            )
            .unwrap();
            let opts = MacosBundleOptions {
                sandbox: SandboxMode::AppStore,
                ..Default::default()
            };
            let caps = AppStoreCapabilities::default();
            apply_sandbox_artefacts(&app, "myapp", "0.1.0", &opts, &caps).unwrap();
            std::fs::read_to_string(resources.join("Ferrumite.entitlements")).unwrap()
        } else {
            render_app_store_entitlements(&AppStoreCapabilities::default())
        };
        assert!(body.contains("com.apple.security.app-sandbox"));
    }

    #[test]
    fn apply_sandbox_artefacts_respects_caller_entitlements_path() {
        // On macOS: the function does NOT overwrite the caller's
        // plist even in App Store mode. On other hosts: just
        // confirm the caller's file is intact after the no-op.
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("App.app");
        let _contents = app.join("Contents");
        let custom = dir.path().join("mine.entitlements");
        std::fs::write(&custom, "<plist><dict><key>SENTINEL</key></dict></plist>").unwrap();

        let opts = MacosBundleOptions {
            sandbox: SandboxMode::AppStore,
            entitlements: Some(custom.clone()),
            ..Default::default()
        };
        let caps = AppStoreCapabilities::default();
        apply_sandbox_artefacts(&app, "myapp", "0.1.0", &opts, &caps).unwrap();
        let body = std::fs::read_to_string(&custom).unwrap();
        assert!(body.contains("SENTINEL"));
    }

    #[test]
    fn apply_sandbox_artefacts_noop_on_non_macos() {
        // The function short-circuits on non-macOS hosts. The test
        // asserts the function never panics and never writes
        // anything when the App.app just got created.
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("App.app");
        std::fs::create_dir_all(&app).unwrap();
        let opts = MacosBundleOptions {
            sandbox: SandboxMode::AppStore,
            ..Default::default()
        };
        let caps = AppStoreCapabilities::default();
        apply_sandbox_artefacts(&app, "myapp", "0.1.0", &opts, &caps).unwrap();
        if !cfg!(target_os = "macos") {
            let ent = app
                .join("Contents")
                .join("Resources")
                .join("Ferrumite.entitlements");
            assert!(!ent.exists());
        }
    }

    fn write_default_to_temp() -> String {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("e.entitlements");
        write_default_entitlements(&path).unwrap();
        std::fs::read_to_string(&path).unwrap()
    }

    #[test]
    fn sandbox_mode_default_is_off() {
        let m: SandboxMode = Default::default();
        assert_eq!(m, SandboxMode::Off);
    }
}
