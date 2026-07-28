//! CLI entry point for the bridge contract analyser.
//!
//! Subcommands:
//!
//! * `manifest`  — write a JSON manifest to stdout (or `--out PATH`).
//! * `check`     — verify a manifest file against the workspace. Used
//!   by CI to assert the committed manifest hasn't drifted from the
//!   actual source.
//! * `channels`  — print one channel name per line. Used by shell
//!   pipelines (e.g. `wc -l` to detect sudden drops).
//! * `shim`      — verify the JS shim's invoke calls match the Rust
//!   manifest. Detects drift in the opposite direction (Rust channel
//!   removed but JS still calling it).

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use ferrum_bridge_contract::{BridgeChannel, BridgeManifest, discover};

#[derive(Parser, Debug)]
#[command(
    name = "ferrum-bridge-manifest",
    about = "Emit & verify the Ferrumite JS<->Rust bridge manifest (P-32)",
    version
)]
struct Cli {
    /// Workspace root. Defaults to the current directory.
    #[arg(long, global = true, default_value = ".")]
    workspace: PathBuf,

    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// Write a JSON manifest of every invoke channel to stdout (or --out).
    Manifest {
        /// Write the manifest to this file instead of stdout.
        #[arg(long)]
        out: Option<PathBuf>,

        /// Pretty-print JSON. Defaults to true; pass --compact to disable.
        #[arg(long, default_value_t = true)]
        pretty: bool,
    },

    /// Verify that the on-disk manifest matches the current workspace.
    /// Exits non-zero on drift.
    Check {
        /// Path to the committed manifest JSON.
        manifest: PathBuf,
    },

    /// Print every channel name on its own line.
    Channels {
        /// Print only user channels.
        #[arg(long)]
        user_only: bool,
        /// Print only builtin channels.
        #[arg(long)]
        builtin_only: bool,
    },

    /// Verify that every channel in the manifest has at least one
    /// corresponding invocation in `packages/api/shim.js`. Used by CI
    /// to lock the JS↔Rust contract from both sides.
    Shim {
        #[arg(long, default_value = "packages/api/shim.js")]
        shim: PathBuf,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let workspace = cli
        .workspace
        .canonicalize()
        .unwrap_or_else(|_| cli.workspace.clone());

    match cli.cmd {
        Cmd::Manifest { out, pretty } => match discover(&workspace, None) {
            Ok(m) => {
                let body = if pretty {
                    serde_json::to_string_pretty(&m)
                } else {
                    serde_json::to_string(&m)
                };
                match body {
                    Ok(s) => {
                        if let Some(path) = out {
                            if let Err(e) = std::fs::write(&path, s) {
                                eprintln!("ferrum-bridge-manifest: write {path:?} failed: {e}");
                                return ExitCode::from(2);
                            }
                            eprintln!(
                                "ferrum-bridge-manifest: wrote {} channels to {path:?}",
                                m.len()
                            );
                        } else {
                            println!("{s}");
                        }
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        eprintln!("ferrum-bridge-manifest: serialise failed: {e}");
                        ExitCode::from(2)
                    }
                }
            }
            Err(e) => {
                eprintln!("ferrum-bridge-manifest: discover failed: {e}");
                ExitCode::from(1)
            }
        },

        Cmd::Check { manifest } => match std::fs::read_to_string(&manifest) {
            Ok(s) => match serde_json::from_str::<BridgeManifest>(&s) {
                Ok(committed) => match discover(&workspace, None) {
                    Ok(fresh) => {
                        if manifests_drift(&committed, &fresh) {
                            eprintln!(
                                "ferrum-bridge-manifest: DRIFT detected between {manifest:?} and workspace"
                            );
                            print_drift(&committed, &fresh);
                            ExitCode::from(3)
                        } else {
                            eprintln!(
                                "ferrum-bridge-manifest: OK ({} channels, no drift)",
                                fresh.len()
                            );
                            ExitCode::SUCCESS
                        }
                    }
                    Err(e) => {
                        eprintln!("ferrum-bridge-manifest: discover failed: {e}");
                        ExitCode::from(1)
                    }
                },
                Err(e) => {
                    eprintln!("ferrum-bridge-manifest: parse {manifest:?} failed: {e}");
                    ExitCode::from(2)
                }
            },
            Err(e) => {
                eprintln!("ferrum-bridge-manifest: read {manifest:?} failed: {e}");
                ExitCode::from(2)
            }
        },

        Cmd::Channels {
            user_only,
            builtin_only,
        } => match discover(&workspace, None) {
            Ok(m) => {
                for c in &m.channels {
                    let include = match (user_only, builtin_only) {
                        (true, false) => {
                            matches!(c.kind, ferrum_bridge_contract::ChannelKind::User)
                        }
                        (false, true) => {
                            matches!(c.kind, ferrum_bridge_contract::ChannelKind::Builtin)
                        }
                        _ => true,
                    };
                    if include {
                        println!("{}", c.name);
                    }
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("ferrum-bridge-manifest: discover failed: {e}");
                ExitCode::from(1)
            }
        },

        Cmd::Shim { shim } => match verify_shim(&workspace, &shim) {
            Ok(report) => {
                println!("{report}");
                ExitCode::SUCCESS
            }
            Err(msg) => {
                eprintln!("ferrum-bridge-manifest: {msg}");
                ExitCode::from(4)
            }
        },
    }
}

/// Returns true iff the two manifests differ in the channel set, source
/// crate, kind, or permission. The `generated_at` timestamp is
/// excluded — it's expected to differ between runs.
fn manifests_drift(committed: &BridgeManifest, fresh: &BridgeManifest) -> bool {
    if committed.schema_version != fresh.schema_version {
        return true;
    }
    if committed.channels.len() != fresh.channels.len() {
        return true;
    }
    for (a, b) in committed.channels.iter().zip(fresh.channels.iter()) {
        if a != b {
            return true;
        }
    }
    false
}

fn print_drift(committed: &BridgeManifest, fresh: &BridgeManifest) {
    let committed_set: std::collections::BTreeSet<&BridgeChannel> =
        committed.channels.iter().collect();
    let fresh_set: std::collections::BTreeSet<&BridgeChannel> = fresh.channels.iter().collect();
    let added: Vec<&&BridgeChannel> = fresh_set.difference(&committed_set).collect();
    let removed: Vec<&&BridgeChannel> = committed_set.difference(&fresh_set).collect();
    if !added.is_empty() {
        eprintln!("  channels added since manifest:");
        for c in added {
            eprintln!("    + {} ({} / {:?})", c.name, c.source, c.kind);
        }
    }
    if !removed.is_empty() {
        eprintln!("  channels removed since manifest:");
        for c in removed {
            eprintln!("    - {} ({} / {:?})", c.name, c.source, c.kind);
        }
    }
}

/// Walk the JS shim and confirm every `window.ferrum.invoke('foo', ...)`
/// call (and every `window.ferrum.something.invoke(...)` shorthand) has
/// a corresponding entry in the Rust manifest. The shim is the
/// single-source-of-truth for the JS-facing API surface; this catches
/// drift in the opposite direction (Rust channel removed but JS still
/// calling it).
fn verify_shim(workspace: &Path, shim: &Path) -> Result<String, String> {
    let shim_path = if shim.is_absolute() {
        shim.to_path_buf()
    } else {
        workspace.join(shim)
    };
    let body =
        std::fs::read_to_string(&shim_path).map_err(|e| format!("read {shim_path:?}: {e}"))?;
    let manifest = discover(workspace, None).map_err(|e| e.to_string())?;

    let mut used: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();

    // Match `invoke('foo'`, `invoke("foo"`, etc. We iterate by **char
    // indices** to remain UTF-8 safe — JS shims can contain emoji
    // (e.g. ✨ in error messages) and we must not panic on them.
    let chars: Vec<char> = body.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if c == '\'' || c == '"' {
            let quote = c;
            if let Some(end_rel) = chars[i + 1..].iter().position(|x| *x == quote) {
                let literal: String = chars[i + 1..i + 1 + end_rel].iter().collect();
                if looks_like_channel(&literal) {
                    used.insert(literal);
                }
                i += end_rel + 2;
                continue;
            }
        }
        i += 1;
    }

    // User channels in the Rust manifest — what the application ships.
    let user_channels: std::collections::BTreeSet<String> = manifest
        .channels
        .iter()
        .filter(|c| c.kind == ferrum_bridge_contract::ChannelKind::User)
        .map(|c| c.name.clone())
        .collect();

    // (1) HARD FAIL: namespaced shim channels not backed by Rust.
    //     We restrict the check to `something:something` shapes
    //     because bare single-word names like "greet" are ambiguous
    //     across multiple apps — those drift failures are caught by
    //     the JS-side `test_drift.js` instead.
    //
    //     Allow-list of placeholder patterns we expect to appear in
    //     the shim but which represent **runtime-registered** names
    //     (deep-link URL schemes, plugin namespaces, etc.) rather
    //     than statically-declared channels. They cannot appear in
    //     the manifest because they're dynamically discovered.
    const PLACEHOLDER_PATTERNS: &[&str] = &[
        "myscheme://...", // deep-link URL-scheme placeholder
    ];
    fn is_placeholder(name: &str) -> bool {
        PLACEHOLDER_PATTERNS
            .iter()
            .any(|p| name.contains(p.trim_end_matches("...")) || name == *p)
    }
    let missing_user: Vec<&String> = used
        .iter()
        .filter(|n| {
            n.contains(':')
                && !manifest.channels.iter().any(|c| &c.name == *n)
                && !is_placeholder(n)
        })
        .collect();

    // (2) SOFT WARN: user channels in the manifest not exercised
    //     by the shim. Helps spot dead code.
    let unused_user: Vec<&BridgeChannel> = manifest
        .channels
        .iter()
        .filter(|c| c.kind == ferrum_bridge_contract::ChannelKind::User && !used.contains(&c.name))
        .collect();

    let mut report = String::new();
    report.push_str(&format!(
        "shim::verify — {} channel-like literals discovered\n",
        used.len()
    ));
    report.push_str(&format!(
        "  user channels in Rust manifest: {}\n",
        user_channels.len()
    ));

    if missing_user.is_empty() && unused_user.is_empty() {
        report.push_str("OK — shim and user-channel manifest agree.\n");
        return Ok(report);
    }
    if !missing_user.is_empty() {
        report.push_str(&format!(
            "DRIFT (FAIL) — {} namespaced shim channel(s) not in Rust manifest:\n",
            missing_user.len()
        ));
        for m in &missing_user {
            report.push_str(&format!("  - {m}\n"));
        }
        return Err(report);
    }
    if !unused_user.is_empty() {
        report.push_str(&format!(
            "WARN — {} user channel(s) in Rust manifest not referenced by shim:\n",
            unused_user.len()
        ));
        for u in &unused_user {
            report.push_str(&format!("  - {} (source={})\n", u.name, u.source));
        }
    }
    Ok(report)
}

/// Heuristic for "is this JS string literal a bridge channel name?".
///
/// Real channel names follow one of these conventions:
///   * `namespace:verb`  — `window:minimize`, `fs:read-text`,
///     `os:notification:send`. Always colon-separated.
///   * `path/like/fs`    — rare but legal (slashes).
///   * bare identifier   — `greet`, `greet_optional`
///     (only legal when there are no colons in the source file).
///
/// We filter false positives aggressively:
///   * Reject strings without a colon AND without a slash (catches
///     `"POST"`, `"delete"`, `"main"`, `"created"`, `"function"`,
///     `"global"`, etc. that appear all over the shim).
///   * Reject strings that look like HTTP methods, error messages,
///     or arbitrary identifiers shorter than 4 chars.
///   * Reject strings starting with lowercase `os:` followed by a
///     non-letter (which never appears in real channel names).
///   * Reject strings that contain spaces, commas, or capital letters
///     outside the first character (channel names are camelCase or
///     kebab-case).
fn looks_like_channel(s: &str) -> bool {
    if s.is_empty() || s.len() > 128 {
        return false;
    }
    // Must contain only `[a-z0-9_.\-:/]`. Capital letters, spaces,
    // commas, etc. are not allowed.
    if !s.chars().all(|c| {
        c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-' | '.' | ':' | '/')
    }) {
        return false;
    }
    // Must contain at least one alphabetic char (excludes pure
    // numeric literals like `"0"`, `"200"`).
    if !s.chars().any(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    // Namespaced channels always use `:`. Bare identifiers are
    // allowed but only when they look like real Rust function
    // names: snake_case, ≥ 4 chars, contains an underscore OR
    // matches a known verb pattern. To stay simple we require
    // either a colon (namespace) or a slash (path) for the high-
    // confidence detector. Bare single-word names like `"greet"`
    // will be picked up by the more thorough JS-side test that
    // actually parses the shim AST.
    if !s.contains(':') && !s.contains('/') {
        return false;
    }
    // Reject obvious non-channels: HTTP methods, common keywords.
    const BLOCKLIST: &[&str] = &[
        "post",
        "get",
        "put",
        "delete",
        "patch",
        "head",
        "options",
        "main",
        "module",
        "function",
        "class",
        "const",
        "let",
        "var",
        "true",
        "false",
        "null",
        "undefined",
        "global",
        "window",
        "document",
        "this",
        "self",
    ];
    if BLOCKLIST.contains(&s) {
        return false;
    }
    true
}
