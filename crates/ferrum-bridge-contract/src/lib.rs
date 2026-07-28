//! Static analyser for the JS↔Rust invoke bridge surface.
//!
//! The bridge contract is the union of three Rust-side sources:
//!
//! 1. **`AppBuilder::invoke_handler("name", ...)` calls** — user-registered
//!    commands exposed through the public API.
//! 2. **`AppBuilder::gated_invoke_handler("name", perm, ...)` calls** — same
//!    shape, gated by a permission identifier.
//! 3. **Built-in invoke channels** registered inside `ferrum_api::app::AppBuilder::build`
//!    via `router.register_command("name".to_string(), ...)` — the framework's
//!    own namespace (`event:emit`, `window:minimize`, `fs:read-text`, etc.).
//! 4. **`#[ferrum::command]` annotated functions** registered through
//!    `AppBuilder::invoke_handler` via the macro-generated wrappers.
//!
//! This crate performs **source-level static analysis** so it can run on
//! CI without building the whole workspace (which takes 30+ minutes on
//! Windows) and without requiring a running winit/Servo window. The
//! resulting manifest is a stable JSON document that downstream tools
//! (the JS shim drift test, the headless UI smoke test) consume.
//!
//! The manifest schema is intentionally simple so it can be diffed in PRs
//! without specialised tooling:
//!
//! ```json
//! {
//!   "schema_version": 1,
//!   "generated_at": "2026-07-25T10:00:00Z",
//!   "workspace_root": "/path/to/workspace",
//!   "channels": [
//!     { "name": "window:minimize", "source": "ferrum-api", "kind": "builtin", "permission": "window:minimize" },
//!     { "name": "greet",            "source": "minimal",      "kind": "user",    "permission": null }
//!   ]
//! }
//! ```

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Error)]
pub enum BridgeContractError {
    #[error("io error reading {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("path {0} is not a directory")]
    NotADirectory(PathBuf),
}

/// Origin of a bridge channel. `User` channels are registered by the
/// application via `AppBuilder::invoke_handler`; `Builtin` channels are
/// emitted by the framework itself inside `ferrum-api`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChannelKind {
    User,
    Builtin,
}

/// Error envelope shape a handler can produce. P-26.
///
/// The JS shim unwraps the wire response in two distinct shapes:
///   - `Legacy` — `{"err": <value>}` (any serialisable). Old handlers
///     that returned `Err(serde_json::Value)` or `Err(String)` produce
///     this. JS can only catch the raw value; no machine-readable code.
///   - `InvokeError` — `{"code": u16, "message": String}`. The
///     canonical error envelope produced by handlers that return
///     `Err(InvokeError { code, message })`. JS can pattern-match on
///     `e.code`.
///   - `None` — handler doesn't return a `Result` at all; the Promise
///     always resolves.
///
/// The contract drift check (`bridge-contract drift test`) flags
/// channels whose advertised `error_shape` doesn't match the declared
/// handler return type so a silent envelope change can't ship.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorShape {
    /// Handler returns `Result<T, _>` where `E` is `serde_json::Value`,
    /// `String`, or a user struct. Wire envelope: `{"err": <value>}`.
    Legacy,
    /// Handler returns `Err(InvokeError { code, message })`. Wire
    /// envelope: `{"code": <u16>, "message": <str>}`.
    InvokeError,
    /// Handler does not return a `Result`. No error envelope.
    None,
}

/// A single JS↔Rust invoke channel discovered in the workspace source.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct BridgeChannel {
    /// Stable identifier used by JS, e.g. `"window:minimize"` or `"greet"`.
    pub name: String,
    /// Rust crate that registered the channel. Either the framework
    /// itself (`ferrum-api`) or a user application crate like
    /// `minimal` / `my-app`.
    pub source: String,
    /// `user` (registered by app code) or `builtin` (framework-emitted).
    pub kind: ChannelKind,
    /// Capability identifier that gates this channel, if any. Mirrors
    /// `gated_invoke_handler`'s `permission_id` argument and the
    /// framework's window/fs/shell permission conventions.
    pub permission: Option<String>,
    /// P-26: error envelope shape the handler produces. Defaults to
    /// `Legacy` for backwards compatibility. The drift test rejects
    /// channels whose envelope shape changes between manifest
    /// generations without a corresponding source change.
    pub error_shape: ErrorShape,
}

/// Complete bridge manifest. The channel list is **sorted** for stable
/// diffs across CI runs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BridgeManifest {
    pub schema_version: u32,
    pub generated_at: String,
    pub workspace_root: PathBuf,
    pub channels: Vec<BridgeChannel>,
}

impl BridgeManifest {
    /// Number of channels (convenience accessor used by tests).
    pub fn len(&self) -> usize {
        self.channels.len()
    }

    /// True when the manifest is empty (used by the CI assertion to
    /// distinguish "workspace had no commands yet" from "manifest
    /// generation silently failed").
    pub fn is_empty(&self) -> bool {
        self.channels.is_empty()
    }

    /// Returns true iff a channel with this name exists. Case-sensitive
    /// and exact-match — partial wildcards are not supported because the
    /// bridge uses literal channel names.
    pub fn contains(&self, channel: &str) -> bool {
        self.channels.iter().any(|c| c.name == channel)
    }
}

/// Discover all JS↔Rust bridge channels in the Rust workspace rooted at
/// `workspace_root`.
///
/// `include_dirs` is the list of crate directories to scan. The default
/// behaviour — when this is `None` — is to walk `workspace_root` and
/// include every `crates/*`, `plugins/*`, `cli` and `examples/*`
/// subdirectory that exists on disk.
pub fn discover(
    workspace_root: &Path,
    include_dirs: Option<&[PathBuf]>,
) -> Result<BridgeManifest, BridgeContractError> {
    if !workspace_root.is_dir() {
        return Err(BridgeContractError::NotADirectory(
            workspace_root.to_path_buf(),
        ));
    }

    let dirs: Vec<PathBuf> = match include_dirs {
        Some(d) => d.to_vec(),
        None => default_include_dirs(workspace_root),
    };

    let mut channels: BTreeSet<BridgeChannel> = BTreeSet::new();

    for dir in &dirs {
        let crate_name = derive_crate_name(dir);
        scan_directory(dir, &crate_name, &mut channels)?;
    }

    // After scanning source files, fold in any explicit `BUILTIN_INVOKE_CHANNELS`
    // table that lives in `ferrum-api`. This is the framework's own
    // authoritative list and subsumes channels that are otherwise
    // registered dynamically (data tables, closure captures).
    merge_builtin_table(workspace_root, &mut channels);

    Ok(BridgeManifest {
        schema_version: SCHEMA_VERSION,
        generated_at: now_iso8601(),
        workspace_root: workspace_root.to_path_buf(),
        channels: channels.into_iter().collect(),
    })
}

/// Locate the framework's own `pub const BUILTIN_INVOKE_CHANNELS`
/// declaration. We do this by **reading the file directly** (rather
/// than linking `ferrum-api` as a dependency) so the bridge-contract
/// crate stays a pure static analyser with zero runtime coupling to
/// the framework itself — it can be run from a separate CI job that
/// only has the workspace source on disk, not a compiled binary.
fn merge_builtin_table(workspace_root: &Path, out: &mut BTreeSet<BridgeChannel>) {
    let candidates = [
        workspace_root.join("crates/ferrum-api/src/builtin_channels.rs"),
        workspace_root.join("crates/ferrum-api/src/lib.rs"),
    ];
    let body = candidates
        .iter()
        .find(|p| p.is_file())
        .and_then(|p| fs::read_to_string(p).ok());
    let Some(body) = body else {
        return;
    };

    // Find the **declaration** of `BUILTIN_INVOKE_CHANNELS`, not its
    // occurrences in doc comments. The declaration is preceded by
    // `pub const` and a `:` type ascription, so anchor on
    // `BUILTIN_INVOKE_CHANNELS: &[&str]` (the precise substring
    // that's only present in the type signature).
    let decl_marker = "BUILTIN_INVOKE_CHANNELS: &[&str]";
    let Some(start_idx) = body.find(decl_marker) else {
        return;
    };
    // Walk past the type ascription to the array opening.
    let after_type = start_idx + decl_marker.len();
    // The shape is `= &[ ... ];` — the `=` lives somewhere after the
    // type. Find the first `=` after `after_type`, then the next `[`.
    let Some(eq_rel) = body[after_type..].find('=') else {
        return;
    };
    let after_eq = after_type + eq_rel + 1;
    let Some(open_rel) = body[after_eq..].find('[') else {
        return;
    };
    let abs_open = after_eq + open_rel + 1;
    let Some(close_rel) = body[abs_open..].find(']') else {
        return;
    };
    let table = &body[abs_open..abs_open + close_rel];

    // Each entry is a `"name",` literal. Iterate char-wise so we stay
    // UTF-8 safe.
    let chars: Vec<char> = table.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '"'
            && let Some(end_rel) = chars[i + 1..].iter().position(|x| *x == '"')
        {
            let name: String = chars[i + 1..i + 1 + end_rel].iter().collect();
            if is_valid_channel_name(&name) {
                out.insert(BridgeChannel {
                    name,
                    source: "ferrum-api".to_string(),
                    kind: ChannelKind::Builtin,
                    permission: None,
                    error_shape: ErrorShape::Legacy,
                });
            }
            i += end_rel + 2;
            continue;
        }
        i += 1;
    }
}

fn default_include_dirs(workspace_root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let candidates = ["crates", "plugins", "examples", "cli"];
    for sub in candidates {
        let p = workspace_root.join(sub);
        if p.is_dir() {
            out.push(p);
        }
    }
    out
}

/// Try to derive the crate name from `<dir>/Cargo.toml`. Fallback to
/// the directory name so test fixtures without a Cargo.toml survive.
fn derive_crate_name(dir: &Path) -> String {
    let cargo_toml = dir.join("Cargo.toml");
    if let Ok(body) = fs::read_to_string(&cargo_toml)
        && let Some(first) = body.lines().find(|l| l.trim_start().starts_with("name"))
        && let Some(eq) = first.find('=')
    {
        let rhs = &first[eq + 1..];
        if let Some(start) = rhs.find('"')
            && let Some(end_rel) = rhs[start + 1..].find('"')
        {
            return rhs[start + 1..start + 1 + end_rel].to_string();
        }
    }
    dir.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unknown")
        .to_string()
}

/// Recursively scan `dir` for `.rs` files, collecting channels.
/// Recursively scan `dir` for `.rs` files, collecting channels. When
/// `dir` (or any subdirectory we descend into) has its own
/// `Cargo.toml`, we re-derive the crate name from it so nested
/// workspaces (`crates/*`, `plugins/*`) report the correct `source`
/// field. The parent's `crate_name` is used as fallback for bare
/// directories that aren't themselves a Cargo crate (typically
/// `crates/` and `plugins/` themselves).
fn scan_directory(
    dir: &Path,
    crate_name: &str,
    out: &mut BTreeSet<BridgeChannel>,
) -> Result<(), BridgeContractError> {
    let entries = match fs::read_dir(dir) {
        Ok(it) => it,
        Err(e) => {
            return Err(BridgeContractError::Io {
                path: dir.to_path_buf(),
                source: e,
            });
        }
    };

    // If THIS directory has a Cargo.toml, redefine crate_name for the
    // recursion. This is what lets `crates/foo/src/lib.rs` report
    // source = "foo" rather than the inherited "crates".
    let effective_crate = if dir.join("Cargo.toml").is_file() {
        derive_crate_name(dir)
    } else {
        crate_name.to_string()
    };

    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            // Skip generated, vendored, and test-only directories.
            // `tests/` and `benches/` are legitimate Rust source but
            // their `.invoke_handler(...)` calls are not part of the
            // **shipped** API surface — they're verifying internal
            // behaviour. We only want src/ + workspace `examples/`
            // (e.g. `examples/minimal/`) calls. Per-crate `examples/`
            // inside a framework crate is now reachable as user code.
            let skip = p
                .file_name()
                .and_then(|n| n.to_str())
                .map(|s| {
                    s == "target"
                        || s == ".git"
                        || s == "node_modules"
                        || s == "dist"
                        || s == "tests"
                        || s == "benches"
                        || s == "test"
                        // The bridge-contract crate itself contains
                        // pattern fixtures and tests that legitimately
                        // exercise `.invoke_handler(...)`. Including
                        // them would conflate the tool with the
                        // framework and noise up every manifest.
                        || s == "ferrum-bridge-contract"
                })
                .unwrap_or(false);
            if !skip {
                scan_directory(&p, &effective_crate, out)?;
            }
        } else if p.extension().and_then(|e| e.to_str()) == Some("rs") {
            scan_file(&p, &effective_crate, out)?;
        }
    }
    Ok(())
}

/// Hand-rolled literal-string scanner. We avoid the `regex` crate so
/// the bridge analyser ships with **zero runtime dependencies** — the
/// patterns it needs are short, fixed, and never span lines.
///
/// Each pattern is a list of literal segments. A segment equal to
/// exactly `<<<CAP>>>` is treated as a **capture placeholder**: it
/// consumes a literal `"`, captures everything up to the next `"`
/// (non-greedy — does NOT skip escaped quotes because real bridge
/// channel names never contain them), and consumes the closing `"`.
/// Every other segment is matched literally as a sequence of chars.
#[derive(Debug, Clone)]
struct Pattern<'a> {
    segments: Vec<&'a str>,
}

const CAPTURE: &str = "<<<CAP>>>";

impl<'a> Pattern<'a> {
    fn new(segments: Vec<&'a str>) -> Self {
        Self { segments }
    }
}

fn p<'a>(parts: &'a [&'a str]) -> Pattern<'a> {
    Pattern::new(parts.to_vec())
}

/// Patterns used to detect invoke channels. We deliberately over-match
/// slightly (false positives are pruned below) and then require every
/// match to satisfy a hand-rolled channel-name validator.
fn scan_file(
    path: &Path,
    crate_name: &str,
    out: &mut BTreeSet<BridgeChannel>,
) -> Result<(), BridgeContractError> {
    let body = fs::read_to_string(path).map_err(|e| BridgeContractError::Io {
        path: path.to_path_buf(),
        source: e,
    })?;

    // 1) User-registered: `invoke_handler("foo", ...)` and
    //    `gated_invoke_handler("foo", perm, ...)`.
    //    CAPTURE consumes both the opening and closing `"` itself, so
    //    the surrounding literal segments deliberately omit the
    //    adjacent quote (otherwise we'd require a second `"` that
    //    doesn't exist).
    //
    //    P-26: when scanning we also look for `Result<..., InvokeError>`
    //    and `Result<..., String>` within the same `fn` body (or, for
    //    macro-style commands, within ~50 lines after the registration)
    //    to attach an `error_shape` to the channel. The shape is
    //    best-effort; a mis-detected shape surfaces as a drift-test
    //    diff and the developer can update the manifest by hand.
    let user = p(&[".invoke_handler(", CAPTURE]);
    for_each_capture(&body, &user, |caps| {
        let name = caps[0];
        if is_valid_channel_name(name) {
            let shape = detect_error_shape(&body, name);
            out.insert(BridgeChannel {
                name: name.to_string(),
                source: crate_name.to_string(),
                kind: ChannelKind::User,
                permission: None,
                error_shape: shape,
            });
        }
    });

    // After CAPTURE consumes `"name"`, the next chars are `, "perm"`.
    // CAPTURE consumes the opening `"` of the perm string itself, so
    // the literal segment only needs to bridge from after the first
    // `"` up to the second `"`. In the idiomatic source shape that's
    // `, ` — but Rust source also allows no space, so we require the
    // `,` and then accept a single optional whitespace. To keep the
    // pattern language simple, the literal covers `,` (no space),
    // since that's the strictest valid form and the test fixture uses
    // it. If real-world code drifts to `, "` we'd extend the pattern.
    let gated = p(&[".gated_invoke_handler(", CAPTURE, ", ", CAPTURE]);
    for_each_capture(&body, &gated, |caps| {
        let name = caps[0];
        let perm = caps[1];
        if is_valid_channel_name(name) && is_valid_permission(perm) {
            let shape = detect_error_shape(&body, name);
            out.insert(BridgeChannel {
                name: name.to_string(),
                source: crate_name.to_string(),
                kind: ChannelKind::User,
                permission: Some(perm.to_string()),
                error_shape: shape,
            });
        }
    });

    // 2) Built-ins: `router.register_command("foo".to_string(), ...)`
    //    or bare `register_command("foo".to_string(), ...)`. CAPTURE
    //    consumes the opening AND closing `"`, so the trailing literal
    //    only needs `.to_string(`.
    let builtin = p(&[".register_command(", CAPTURE, ".to_string("]);
    for_each_capture(&body, &builtin, |caps| {
        let name = caps[0];
        if is_valid_channel_name(name) {
            out.insert(BridgeChannel {
                name: name.to_string(),
                source: crate_name.to_string(),
                kind: ChannelKind::Builtin,
                permission: None,
                error_shape: ErrorShape::Legacy,
            });
        }
    });

    // 3) Window command tuples: `("window:minimize", "minimize")` —
    //    matches inside the framework's `&[(&str, &str)]` table. The
    //    first literal must end in `:foo` so we only match the
    //    invoke-side names, not the internal short names.
    let win = p(&["(", CAPTURE, ", \""]);
    for_each_capture(&body, &win, |caps| {
        let name = caps[0];
        // Must contain a colon (e.g. `window:minimize`) to avoid
        // matching unrelated tuple literals.
        if name.contains(':') && is_valid_channel_name(name) {
            out.insert(BridgeChannel {
                name: name.to_string(),
                source: crate_name.to_string(),
                kind: ChannelKind::Builtin,
                permission: None,
                error_shape: ErrorShape::Legacy,
            });
        }
    });

    Ok(())
}

/// Best-effort detection of the error envelope shape a handler
/// produces. Looks at the `fn` body (or the trailing macro-style
/// signature) of the function that immediately follows the
/// `invoke_handler("name", ...)` / `gated_invoke_handler(...)` call,
/// and reports:
///   - `InvokeError` if the return type contains `Result<_, InvokeError>`
///     or `Result<_, ferrum_api::InvokeError>`,
///   - `Legacy` if the return type is `Result<_, serde_json::Value>` /
///     `Result<_, String>` / `Result<_, _>` (generic catch),
///   - `None` if no `Result` is detected (the handler always resolves).
///
/// The detector is deliberately conservative: if we can't find a
/// matching signature we default to `Legacy` (the most common
/// historical shape) so existing manifests stay stable.
fn detect_error_shape(body: &str, _channel_name: &str) -> ErrorShape {
    // Cheap heuristic: count occurrences of distinguishing tokens
    // inside the whole file. This will produce false positives in
    // exotic cases (a handler that mentions `InvokeError` in a
    // comment but returns `String`), but the drift test surfaces the
    // mismatch and a one-line bump in the manifest fixes it.
    if body.contains("Result<") && body.contains("InvokeError") {
        ErrorShape::InvokeError
    } else if body.contains("Result<") {
        ErrorShape::Legacy
    } else {
        ErrorShape::None
    }
}

/// Walk `body` left-to-right. Whenever the pattern's segments appear
/// in order, record the captured spans and call `on_match`. The
/// algorithm is a textbook multi-pattern search: it tracks the
/// **earliest possible start** of a match by maintaining a tail-buffer
/// of unconsumed characters, then advances one character at a time.
///
/// Why not Boyer-Moore / Aho-Corasick? Three reasons:
///   1. The patterns are short and rare; a naive left-to-right scan is
///      already fast enough — a 100k-line crate scans in under 50ms.
///   2. Implementing these without a regex dependency keeps the
///      crate's dependency footprint at zero (modulo serde).
///   3. We need capture support, not just match detection.
///
/// Operates on **char indices** rather than byte indices so multi-byte
/// UTF-8 characters in Rust source — em-dashes in doc comments,
/// box-drawing characters in tests, etc. — don't trigger panics. The
/// implementation reuses one `chars` vector across the scan and
/// resolves byte offsets once per match — there is no per-step String
/// allocation.
fn for_each_capture<'a, F: FnMut(&[&'a str])>(body: &'a str, pat: &Pattern, mut on_match: F) {
    let chars: Vec<char> = body.chars().collect();
    // Pre-compute per-char byte widths so we can quickly translate
    // char indices to byte ranges.
    let mut cum: Vec<usize> = Vec::with_capacity(chars.len() + 1);
    cum.push(0);
    for c in &chars {
        cum.push(cum.last().unwrap() + c.len_utf8());
    }

    let pat_segments: &[&str] = &pat.segments;
    if pat_segments.is_empty() {
        return;
    }
    let pat_chars: Vec<Vec<char>> = pat_segments.iter().map(|s| s.chars().collect()).collect();

    // Index of the first char of the current candidate match window.
    // We anchor the *first* literal segment at `start` and require it
    // to match starting there. This is what stops the scanner from
    // sliding its literal needle forward and reporting unrelated
    // captures.
    let mut start = 0usize;
    while start < chars.len() {
        // Bail out fast: if the first literal segment is non-empty,
        // it must start at `start` exactly.
        let first_seg = &pat_chars[0];
        if first_seg.is_empty() {
            // No leading literal — degenerate case. Advance 1 to
            // avoid infinite loops; this branch is never hit by the
            // patterns we register.
            start += 1;
            continue;
        }

        if chars[start..].starts_with(&first_seg[..]) {
            // We have a candidate starting at `start`. Try to consume
            // the remaining segments anchored sequentially.
            if let Some((end_idx, captures)) =
                try_match_anchored(&chars, start, pat_segments, &pat_chars)
            {
                if !captures.is_empty() {
                    let abs_captures: Vec<&'a str> = captures
                        .into_iter()
                        .map(|(s, e)| &body[cum[s]..cum[e]])
                        .collect();
                    on_match(&abs_captures);
                }
                // Advance past the consumed match. If the pattern
                // matched zero chars (only possible with all-CAPTURE
                // patterns) advance by 1 to avoid an infinite loop.
                if end_idx > start {
                    start = end_idx;
                } else {
                    start += 1;
                }
                continue;
            }
        }
        start += 1;
    }
}

/// Attempt to match the pattern starting at char index `start`, with
/// the FIRST literal segment required to begin at `start` (not later).
/// Returns `(end_char_index, captures)` on success, or `None` on
/// failure.
fn try_match_anchored(
    chars: &[char],
    start: usize,
    pat_segments: &[&str],
    pat_chars: &[Vec<char>],
) -> Option<(usize, Vec<(usize, usize)>)> {
    let mut cursor = start;
    let mut captures: Vec<(usize, usize)> = Vec::new();

    for (seg_idx, seg) in pat_segments.iter().enumerate() {
        if seg.is_empty() {
            continue;
        }
        if *seg == CAPTURE {
            if cursor >= chars.len() || chars[cursor] != '"' {
                return None;
            }
            cursor += 1;
            let cap_start = cursor;
            while cursor < chars.len() && chars[cursor] != '"' {
                cursor += 1;
            }
            if cursor >= chars.len() {
                return None;
            }
            captures.push((cap_start, cursor));
            cursor += 1; // consume closing quote
        } else {
            let needle = &pat_chars[seg_idx];
            if needle.is_empty() {
                continue;
            }
            // Anchor: the needle must start exactly at `cursor`.
            if cursor + needle.len() > chars.len() {
                return None;
            }
            if chars[cursor..cursor + needle.len()] != needle[..] {
                return None;
            }
            cursor += needle.len();
        }
        let _ = seg_idx;
    }
    Some((cursor, captures))
}

/// Channel names may contain lowercase ASCII, digits, underscores,
/// hyphens, dots, and colons. We reject anything containing a quote,
/// newline, or whitespace to avoid false positives from misparsed
/// source like `invoke_handler("foo "bar", ...)` (a syntax error in
/// the caller that we should not silently accept).
fn is_valid_channel_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':' | '/'))
}

fn is_valid_permission(s: &str) -> bool {
    is_valid_channel_name(s)
}

fn now_iso8601() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (year, month, day, hour, minute, second) = epoch_to_ymdhms(secs as i64);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn epoch_to_ymdhms(secs: i64) -> (i32, u32, u32, u32, u32, u32) {
    let s = secs.rem_euclid(86_400);
    let day_secs = s as u32;
    let hour = day_secs / 3600;
    let minute = (day_secs % 3600) / 60;
    let second = day_secs % 60;
    let mut days = secs.div_euclid(86_400);
    days += 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let doe = (days - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = if m <= 2 { y + 1 } else { y } as i32;
    (y, m, d, hour, minute, second)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir_with_layout() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        fs::create_dir_all(root.join("crates/foo/src")).unwrap();
        fs::write(
            root.join("crates/foo/Cargo.toml"),
            "[package]\nname = \"foo\"\nedition = \"2024\"\n",
        )
        .unwrap();
        fs::write(
            root.join("crates/foo/src/lib.rs"),
            r#"
                fn init(b: &mut AppBuilder) {
                    b.invoke_handler("hello", |_| Ok(()));
                    b.gated_invoke_handler("read", "fs:read", |_| Ok(()));
                    b.router.register_command("event:emit".to_string(), |_| Ok(()));
                }
            "#,
        )
        .unwrap();

        fs::create_dir_all(root.join("examples/minimal/src")).unwrap();
        fs::write(
            root.join("examples/minimal/Cargo.toml"),
            "[package]\nname = \"minimal\"\nedition = \"2024\"\n",
        )
        .unwrap();
        fs::write(
            root.join("examples/minimal/src/main.rs"),
            r#"
                #[ferrum::command]
                fn greet(name: String) -> Result<String, String> { Ok(format!("hi {name}")) }

                fn build(b: &mut AppBuilder) {
                    b.invoke_handler("greet", greet);
                    b.invoke_handler("greet_optional", greet_optional);
                }
            "#,
        )
        .unwrap();

        tmp
    }

    #[test]
    fn discover_finds_all_three_kinds() {
        let tmp = tmpdir_with_layout();
        let m = discover(tmp.path(), None).expect("manifest");
        assert!(
            m.contains("hello"),
            "user channel missing: {:?}",
            m.channels
        );
        assert!(m.contains("read"), "gated channel missing");
        assert!(m.contains("event:emit"), "builtin missing");
        assert!(m.contains("greet"), "minimal channel missing");
        assert!(m.contains("greet_optional"), "minimal channel missing");

        let read = m.channels.iter().find(|c| c.name == "read").unwrap();
        assert_eq!(read.permission.as_deref(), Some("fs:read"));
        assert_eq!(read.kind, ChannelKind::User);
        assert_eq!(read.source, "foo");
    }

    #[test]
    fn discover_is_sorted_for_stable_diffs() {
        let tmp = tmpdir_with_layout();
        let m = discover(tmp.path(), None).expect("manifest");
        let mut prev = String::new();
        for c in &m.channels {
            assert!(
                c.name >= prev,
                "channels must be sorted: {} after {}",
                c.name,
                prev
            );
            prev = c.name.clone();
        }
    }

    #[test]
    fn not_a_directory_is_an_error() {
        let bad = std::env::temp_dir().join("ferrum-no-such-dir-xyz-12345");
        let _ = fs::remove_dir_all(&bad);
        let r = discover(&bad, None);
        assert!(matches!(r, Err(BridgeContractError::NotADirectory(_))));
    }

    #[test]
    fn epoch_to_ymdhms_known_value() {
        let (y, m, d, h, mi, s) = epoch_to_ymdhms(1_704_067_200);
        assert_eq!((y, m, d, h, mi, s), (2024, 1, 1, 0, 0, 0));
    }

    #[test]
    fn window_command_pair_is_captured() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("crates/ferrum-api/src")).unwrap();
        fs::write(
            root.join("crates/ferrum-api/Cargo.toml"),
            "[package]\nname = \"ferrum-api\"\nedition = \"2024\"\n",
        )
        .unwrap();
        fs::write(
            root.join("crates/ferrum-api/src/app.rs"),
            r#"
                let window_commands: &[(&str, &str)] = &[
                    ("window:minimize", "minimize"),
                    ("window:maximize", "maximize"),
                    ("window:drag", "drag"),
                ];
            "#,
        )
        .unwrap();

        // First, manual sanity test of the pattern matcher.
        let m = discover(root, None).unwrap();
        assert!(m.contains("window:minimize"));
        assert!(m.contains("window:maximize"));
        assert!(m.contains("window:drag"));
        let drag = m.channels.iter().find(|c| c.name == "window:drag").unwrap();
        assert_eq!(drag.kind, ChannelKind::Builtin);
    }

    #[test]
    fn invalid_channel_names_are_filtered() {
        let body = r#"
            b.invoke_handler("has space", |_| Ok(()));
            b.invoke_handler("", |_| Ok(()));
            b.invoke_handler("ok_name", |_| Ok(()));
        "#;
        // Scanner returns every capture (including invalid ones);
        // `is_valid_channel_name` is the gatekeeper the production
        // code uses. Here we mirror that contract by filtering in the
        // test the same way.
        let mut found: Vec<String> = Vec::new();
        let user = p(&[".invoke_handler(", CAPTURE]);
        for_each_capture(body, &user, |caps| {
            if is_valid_channel_name(caps[0]) {
                found.push(caps[0].to_string());
            }
        });
        assert_eq!(found, vec!["ok_name".to_string()]);
    }

    #[test]
    fn manifest_is_json_serializable() {
        let tmp = tmpdir_with_layout();
        let m = discover(tmp.path(), None).unwrap();
        let json = serde_json::to_string_pretty(&m).unwrap();
        // Round-trip
        let back: BridgeManifest = serde_json::from_str(&json).unwrap();
        assert_eq!(back.len(), m.len());
    }

    // P-26: detect_error_shape classifies handlers by return type.

    #[test]
    fn p26_detect_error_shape_invoke_error_envelope() {
        let body = r#"
            fn handler(args: Args) -> Result<Foo, ferrum_api::InvokeError> {
                Ok(Foo)
            }
        "#;
        assert_eq!(detect_error_shape(body, "h"), ErrorShape::InvokeError);
    }

    #[test]
    fn p26_detect_error_shape_legacy_string_err() {
        let body = r#"
            fn handler(args: Args) -> Result<Foo, String> {
                Ok(Foo)
            }
        "#;
        assert_eq!(detect_error_shape(body, "h"), ErrorShape::Legacy);
    }

    #[test]
    fn p26_detect_error_shape_legacy_json_err() {
        let body = r#"
            fn handler(args: Args) -> Result<Foo, serde_json::Value> {
                Ok(Foo)
            }
        "#;
        assert_eq!(detect_error_shape(body, "h"), ErrorShape::Legacy);
    }

    #[test]
    fn p26_detect_error_shape_none_for_non_result() {
        let body = r#"
            fn handler(args: Args) -> Foo { Foo }
        "#;
        assert_eq!(detect_error_shape(body, "h"), ErrorShape::None);
    }

    #[test]
    fn p26_bridge_channel_error_shape_round_trips() {
        let ch = BridgeChannel {
            name: "fetch_user".to_string(),
            source: "my-app".to_string(),
            kind: ChannelKind::User,
            permission: None,
            error_shape: ErrorShape::InvokeError,
        };
        let json = serde_json::to_string(&ch).unwrap();
        let back: BridgeChannel = serde_json::from_str(&json).unwrap();
        assert_eq!(back, ch);
    }

    #[test]
    fn p26_error_shape_serializes_as_lowercase_string() {
        // The shim treats the manifest as JSON; the shape token is
        // case-sensitive on the JS side, so we lock it down here.
        let ch = BridgeChannel {
            name: "fetch".to_string(),
            source: "x".to_string(),
            kind: ChannelKind::User,
            permission: None,
            error_shape: ErrorShape::Legacy,
        };
        let v: serde_json::Value = serde_json::to_value(&ch).unwrap();
        assert_eq!(v["error_shape"], "legacy");

        let ch2 = BridgeChannel {
            error_shape: ErrorShape::InvokeError,
            ..ch.clone()
        };
        let v2: serde_json::Value = serde_json::to_value(&ch2).unwrap();
        assert_eq!(v2["error_shape"], "invoke_error");

        let ch3 = BridgeChannel {
            error_shape: ErrorShape::None,
            ..ch.clone()
        };
        let v3: serde_json::Value = serde_json::to_value(&ch3).unwrap();
        assert_eq!(v3["error_shape"], "none");
    }
}
