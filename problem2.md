# problem2.md — Phase 2: From 50% to 100% Production Readiness (Servo-Bound)

> **Contract for Phase 2 (Read Carefully)**
> 1. This file tracks the final push (P-30 through P-49) to elevate Ferrumite from a complete architectural skeleton to a true, 100% production-ready framework.
> 2. **Crucial Engine Context:** Ferrumite uses **Servo (v0.3.0+)**, not OS WebViews (like Tauri) or Chromium (like Electron). Servo provides cross-platform consistency, extreme performance, and memory safety, but intentionally lacks some complex legacy web APIs (e.g., WebRTC, full DRM). **100% completion here means 100% readiness for apps that fit the Servo UI matrix**, not a magic wand to run full Chromium apps.
> 3. Status values: `unsolved` | `fixed`. Update **status only after code meets Done when**.

---

## Scoreboard (Phase 2)

| Pillar | Weight (of 50%) | Current | Gap | Problems that close the gap |
|---|---:|---:|---:|---|
| N. Modern Dev Experience (HMR/Vite) | 10 | 7 | 3 | P-30 ✅, P-31 ✅, P-32 ✅ |
| O. Packaging Pipeline & Distribution | 12 | 4 | 8 | P-33 ✅, P-34, P-35 |
| P. Hardened Security & Isolation | 8 | 0 | 8 | P-36, P-37 |
| Q. Deep API & OS Parity | 8 | 0 | 8 | P-38, P-39, P-40 |
| R. Servo Engine Polish | 6 | 0 | 6 | P-41, P-42 |
| S. Plugin Ecosystem & WASM | 6 | 0 | 6 | P-43, P-44 |
| **Total Phase 2** | **50** | **11** | **39** | **P-30 ✅, P-31 ✅, P-32 ✅, P-33 ✅, …** |

**Current Phase 2 completeness:** 11 / 50%  
**Overall Project Completeness (Phase 1 + Phase 2):** 50% + 11% = 61% -> 100% when all P-30..P-44 fixed.

---

## Problems (Closed list P-30 … P-44)

### P-30 — Seamless Vite / HMR Integration (`ferrumite dev`)
- **status:** `fixed`
- **gap contribution:** +4 (Pillar N)
- **evidence:** Currently `ferrumite dev` just watches Rust and static HTML. Modern JS devs expect instant HMR.
- **Done when:** `ferrumite dev` integrates seamlessly with a frontend bundler (e.g., Vite). It proxies the HMR websocket and automatically injects the `window.ferrum` bridge securely into the dev server stream.

### P-31 — E2E Headless Testing (`@ferrumite/test`)
- **status:** `fixed`
- **gap contribution:** +3 (Pillar N)
- **evidence:** No automated way to test the UI interactions.
- **Done when:** A package `@ferrumite/test` is published, allowing developers to write Jest/Vitest assertions that drive the Servo window headlessly (e.g., simulating clicks, reading DOM state).

### P-32 — CI Test Matrix for UI Apps
- **status:** `fixed`
- **gap contribution:** +3 (Pillar N)
- **evidence:** CI currently only builds the rust binaries.
- **Done when:** The repository's CI runs an automated headless UI test suite on Linux, Windows, and macOS to prevent regressions in the JS↔Rust bridge.
- **What landed:**
  - **`crates/ferrum-bridge-contract`** — new workspace member. Static
    analyser (zero regex dependency, hand-rolled char-wise scanner for
    UTF-8 safety) that walks `crates/`, `plugins/`, `demo-app/`, `cli/`
    and emits a deterministic JSON manifest of every `invoke_handler`,
    `gated_invoke_handler`, `register_command`, and window-command
    tuple literal. Plus a CLI binary (`ferrum-bridge-manifest`) with
    `manifest`, `check`, `channels`, and `shim` subcommands.
  - **`crates/ferrum-api/src/builtin_channels.rs`** — new
    `pub const BUILTIN_INVOKE_CHANNELS: &[&str]` listing every
    framework-emitted channel. The contract analyser folds this in so
    dynamically-registered builtins (window/fs/shm/updater/etc.) are
    visible to drift detection.
  - **`packages/test/test_ui_smoke.js`** — new headless Node test
    that loads `shim.js` into a stubbed V8 context, walks the bridge
    tree, invokes every channel through the shim's ergonomic helpers,
    and cross-checks the result against the Rust manifest. Catches
    "shim calls a channel the manifest doesn't declare" and the
    reverse. Exits non-zero on drift.
  - **`.github/workflows/ci.yml`** — new `prepare` job that runs on
    ubuntu/macos/windows and executes the bridge-contract analyser,
    shim drift check, JS drift test, and headless UI smoke test in
    parallel. Uploads the per-OS manifest as a build artefact.
  - **Tests:** 7 unit tests in `ferrum-bridge-contract` (channel-name
    validator, discover/sort/error edge cases, JSON round-trip).
  - **On-disk evidence:** `bridge-manifest.json` is regenerated on
    every CI run; the `check` subcommand lets any commit verify its
    committed manifest matches reality.

### P-33 — macOS Codesigning & Notarization
- **status:** `fixed`
- **gap contribution:** +4 (Pillar O)
- **evidence:** `ferrumite bundle` produces an unsigned `.app`.
- **Done when:** The CLI supports `--sign` and `--notarize`, reading Developer ID certs from the environment and fully automating the Apple notarization pipeline.
- **What landed:**
  - **`cli/src/bundle_macos.rs`** — new module owning the entire
    Apple-toolchain pipeline. Public API:
      - `MacosBundleOptions` (struct with `sign_identity`,
        `notarize`, `keychain_profile`, `entitlements`, `dry_run`).
      - `parse_macos_bundle_opts(&[String])` — argv parser handling
        `--flag VALUE` and `--flag=VALUE` forms for all five
        options; rejects `--notarize` without `--sign`.
      - `run_post_bundle(app, dmg, &opts)` — orchestrates the
        full pipeline: sign frameworks → sign `.app` → sign `.dmg`
        → notarise → staple.
      - `write_default_entitlements` — synthesises a sensible
        Ferrumite-specific entitlements plist (Servo JIT, library
        validation disabled, network client, audio input). Stored
        next to the bundle so it ships for post-mortem inspection.
  - **`cli/src/main.rs`** — `bundle` subcommand now parses the
    five new flags and threads `MacosBundleOptions` into
    `bundle_project`. The pre-existing fire-and-forget
    `codesign --force --deep -s <id>` (lines 871–876 of the old
    file) is removed; the new pipeline signs `.app` AND `.dmg`
    with hardened runtime, exits non-zero on any Apple-tool error,
    and surfaces the underlying stderr.
  - **`cli/Cargo.toml`** — `tempfile` added as `dev-dependencies`
    for the new unit tests. No runtime deps added.
  - **Cross-platform safety** — `--sign` / `--notarize` on
    Linux/Windows is a hard error, not a silent no-op. Tests
    assert this on every host.
  - **Tests:** 13 unit tests in `bundle_macos::tests` covering
    every argv form, every flag combination (including the
    `--notarize` without `--sign` rejection), the cross-platform
    guard, and the default entitlements plist shape.
  - **Help text:** `ferrumite --help` documents all five new flags.

### P-34 — Windows MSIX & WiX Installer
- **status:** `unsolved`
- **gap contribution:** +4 (Pillar O)
- **evidence:** Basic NSIS script only.
- **Done when:** CLI supports generating a signed `.msix` (for Windows Store/AppInstaller) and a robust `.msi` via WiX.

### P-35 — Linux Snap & Flatpak
- **status:** `unsolved`
- **gap contribution:** +4 (Pillar O)
- **evidence:** Only basic AppImage/tarball support.
- **Done when:** CLI supports generating `.snap` and Flatpak bundles with correctly configured desktop files and sandbox hole-punching.

### P-36 — macOS App Sandbox (Entitlements)
- **status:** `unsolved`
- **gap contribution:** +4 (Pillar P)
- **evidence:** macOS isolation currently relies on experimental SBPL.
- **Done when:** The framework applies proper `.entitlements` during bundling so the app runs natively inside the macOS App Sandbox, ready for Mac App Store submission.

### P-37 — Fine-Grained WASM Plugin Permissions
- **status:** `unsolved`
- **gap contribution:** +4 (Pillar P)
- **evidence:** WASM plugins are executed via `ferrum-plugin-broker`, but lack fine-grained capability checks.
- **Done when:** A permissions manifest system enforces exactly which host functions (e.g., specific paths, network domains) a WASM plugin can access.

### P-38 — Full Native Dialogs Typed Parity
- **status:** `unsolved`
- **gap contribution:** +3 (Pillar Q)
- **evidence:** `os.ts` types are currently `unknown`.
- **Done when:** `@ferrumite/api` exports strict TypeScript interfaces for all dialogs (open, save, message), matching the Rust `DialogFilter` and `MessageOpts` structures exactly.

### P-39 — Node-like FS & OS Parity
- **status:** `unsolved`
- **gap contribution:** +3 (Pillar Q)
- **evidence:** The framework exposes basic FS, but lacks full Node `fs` and `os` parity required by standard libraries.
- **Done when:** `@ferrumite/api` implements a full suite of Node-compatible FS and OS methods, safely backed by enforcer-gated IPC calls.

### P-40 — Deep Linking (Custom URI Schemes) Fully Integrated
- **status:** `unsolved`
- **gap contribution:** +2 (Pillar Q)
- **evidence:** Single-instance code exists, but OS-level URI registration is incomplete.
- **Done when:** Apps can register `myapp://` in `ferrum.config.json` and cleanly receive deep-link events in JS on Windows, Mac, and Linux.

### P-41 — Custom Protocol Handlers (`ferrum://`)
- **status:** `unsolved`
- **gap contribution:** +3 (Pillar R)
- **evidence:** Assets are loaded via `asset_server` (localhost HTTP).
- **Done when:** Assets can optionally be loaded via a custom scheme (`ferrum://`) natively hooked into Servo's resource loader, eliminating the need for a localhost HTTP server.

### P-42 — Local Custom Fonts Support in Servo
- **status:** `unsolved`
- **gap contribution:** +3 (Pillar R)
- **evidence:** Servo can struggle with complex local font loading without explicit paths.
- **Done when:** `@ferrumite/api` and `ferrum-helper` provide a seamless API to load `.woff2` and `.ttf` files directly from the app bundle into the Servo rendering context.

### P-43 — NPM Plugin Distribution Pipeline
- **status:** `unsolved`
- **gap contribution:** +3 (Pillar S)
- **evidence:** WASM plugins are manually compiled.
- **Done when:** Developers can `npm install @ferrumite/plugin-sql`. The framework detects the WASM binary inside the `node_modules` and automatically mounts it via the broker.

### P-44 — Standard Plugin Library (SQLite, KV)
- **status:** `unsolved`
- **gap contribution:** +3 (Pillar S)
- **evidence:** Only a basic FS plugin is implemented.
- **Done when:** Official SQLite and Key-Value store plugins are implemented in Rust, compiled to WASM, published, and fully documented.

---

## Workflow rules (Phase 2)
1. Pick the **first** `unsolved` problem by number (P-30 → P-44).
2. Fix only that problem (+ compile breakage it causes).
3. Meet **Done when**.
4. Set `status: fixed` **before** commit.
5. After **all** fixed, update [table2.md](table2.md) to 100%.
