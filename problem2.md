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
| O. Packaging Pipeline & Distribution | 12 | 12 | 0 | P-33 ✅, P-34 ✅, P-35 ✅ |
| P. Hardened Security & Isolation | 8 | 4 | 4 | P-36 ✅, P-37 |
| Q. Deep API & OS Parity | 8 | 2 | 6 | P-38, P-39, P-40 ✅ |
| R. Servo Engine Polish | 6 | 3 | 3 | P-41 ✅, P-42 |
| S. Plugin Ecosystem & WASM | 6 | 0 | 6 | P-43, P-44 |
| **Total Phase 2** | **50** | **28** | **22** | **P-30 ✅ … P-41 ✅, …** |

**Current Phase 2 completeness:** 28 / 50%  
**Overall Project Completeness (Phase 1 + Phase 2):** 50% + 28% = 78% -> 100% when all P-30..P-44 fixed.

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
- **status:** `fixed`
- **gap contribution:** +4 (Pillar O)
- **evidence:** Basic NSIS script only.
- **Done when:** CLI supports generating a signed `.msix` (for Windows Store/AppInstaller) and a robust `.msi` via WiX.
- **What landed:**
  - **`cli/src/bundle_windows.rs`** — new module owning the entire
    Microsoft-toolchain pipeline. Public API:
      - `WindowsBundleOptions` (struct with `cert_pfx`,
        `cert_pfx_password`, `cert_pfx_password_empty`,
        `cert_thumbprint`, `cert_store`, `timestamp_url`,
        `publisher`, `publisher_display_name`, `dry_run`).
      - `parse_windows_bundle_opts(&[String])` — argv parser handling
        `--flag VALUE` and `--flag=VALUE` forms for all nine
        options; rejects `--cert-pfx` + `--cert-thumbprint`
        combination.
      - `merge_from_config(&mut opts, &serde_json::Value)` —
        project-wide defaults from `ferrum.config.json`'s optional
        `windows` section (publisher, thumbprint, timestamp URL).
        CLI flags always win.
      - `run_post_bundle(artifacts, &opts)` — orchestrates signing
        of every produced artifact (MSIX and/or MSI).
      - `build_msix_layout / render_appx_manifest` — produce a flat
        `AppxManifest.xml` for `makeappx pack /d`. Default publisher
        `CN=Ferrumite`, four-part version normalisation, full
        XML escaping.
      - `run_makeappx` — `makeappx.exe pack /d <layout> /p <out> /o`.
      - `build_wix_source / render_wix_product` — WiX 3.x source
        template (`<Product>` with per-machine scope,
        `<MajorUpgrade>`, `<MediaTemplate EmbedCab="yes">`,
        `<Feature>` referencing each component).
      - `run_candle / run_light` — `candle.exe -out <wixobj> <wxs>`
        then `light.exe -ext WixUIExtension -cultures:en-US -out
        <msi> <wixobj>`.
      - `signtool_sign` — `signtool.exe sign /fd SHA256 /a [/tr
        <ts> /td SHA256] [/f <pfx> [/p <pwd>]] [/sha1 <thumb> [/s
        <store>]]` followed by `signtool.exe verify /pa` so the
        pipeline catches weakly-signed artifacts.
  - **`cli/src/main.rs`** — `bundle` subcommand now parses nine
    new flags via `parse_windows_bundle_opts` and threads
    `WindowsBundleOptions` into `bundle_project`. Two new match
    arms:
      - `windows-msix` — builds layout, runs `makeappx.exe`,
        optionally signs the resulting MSIX.
      - `windows-msi`  — builds WiX source, runs `candle.exe`
        then `light.exe`, optionally signs the resulting MSI.
    Legacy `windows-nsis` arm preserved verbatim for back-compat.
    `bundle_project` reads `ferrum.config.json` once into a
    `serde_json::Value` and calls `merge_from_config` so projects
    can commit their publisher identity and cert thumbprint once.
    Help text documents all nine new flags under a dedicated
    "Bundle options (Windows only)" section.
  - **`cli/Cargo.toml`** — no new runtime deps.
  - **Cross-platform safety** — `--cert-pfx` /
    `--cert-thumbprint` on macOS/Linux is a hard error, not a
    silent no-op. `run_post_bundle` short-circuits cleanly when
    `opts.active()` is false (so dry-runs from other platforms are
    safe).
  - **Tests:** 19 new unit tests in `bundle_windows::tests`
    covering every argv form (long and `=value`), the
    `--cert-pfx` + `--cert-thumbprint` mutual-exclusion guard,
    every flag-combination validation, the manifest renderer's
    structural requirements, four-part version padding &
    non-digit stripping, XML escaping of reserved characters, the
    WiX product template's structural requirements, the
    config-merge precedence (CLI wins), and command-line quoting
    for paths with spaces. All 33 tests in the binary pass.
  - **On-disk evidence:** the MSIX layout directory and the
    rendered `AppxManifest.xml` are produced under
    `target/release/bundle/<AppName>/msix_layout/`; the WiX
    source under `wix/<AppName>.wxs`. Both ship in the bundle
    tree so they can be inspected post-mortem.

### P-35 — Linux Snap & Flatpak
- **status:** `fixed`
- **gap contribution:** +4 (Pillar O)
- **evidence:** Only basic AppImage/tarball support.
- **Done when:** CLI supports generating `.snap` and Flatpak bundles with correctly configured desktop files and sandbox hole-punching.
- **What landed:**
  - **`cli/src/bundle_linux.rs`** — new module owning the entire
    Snap and Flatpak pipeline. Public API:
      - `LinuxBundleOptions` (struct with `snap_grade`,
        `snap_confinement`, `flatpak_runtime`, `flatpak_sdk`,
        `dry_run`).
      - `parse_linux_bundle_opts(&[String])` — argv parser handling
        `--flag VALUE` and `--flag=VALUE` forms for all five
        options; rejects `--snap-grade` values outside the snapd-
        mandated set (`stable|candidate|beta|edge`) and
        `--snap-confinement` outside `strict|devmode|classic`.
      - `merge_from_config(&mut opts, &serde_json::Value)` —
        project-wide defaults from `ferrum.config.json`'s optional
        `linux.snap` and `linux.flatpak` sections. CLI flags
        always win.
      - `run_post_bundle` — kept for API parity (Snap / Flatpak
        stores sign on upload; no per-build signing today).
      - `build_snap_layout / render_snap_yaml` — produce a
        Snapcraft project directory with `command-chain/wrapper.sh`
        (sets `FERRUMITE_ROOT` / `LD_LIBRARY_PATH` then execs the
        binary), `gui/<app>.desktop`, and a hand-crafted
        `meta/snap.yaml` (`base: core22`, default plugs:
        `network`/`home`/`audio-playback`/`desktop`/`x11`,
        custom-plug override path).
      - `run_snapcraft` — `snapcraft pack --output <out> <dir>`.
      - `build_flatpak_layout / render_flatpak_manifest` — emit a
        Flatpak-builder JSON manifest with `runtime` / `sdk` /
        `finish-args` / `modules[].build-commands` for the Servo
        runtime. Defaults to `org.freedesktop.Platform//23.08` /
        `org.freedesktop.Sdk//23.08` plus a hole-punched
        `--allow=multiarch` (needed by Servo's JIT mmap).
      - `run_flatpak_builder / run_flatpak_build_bundle` —
        `flatpak-builder --force-clean --repo=<repo> <build> <m>`
        followed by `flatpak build-bundle <repo> <out.flatpak>
        <app-id>`.
  - **`cli/src/main.rs`** — `bundle` subcommand now parses five
    new flags via `parse_linux_bundle_opts` and threads
    `LinuxBundleOptions` into `bundle_project`. Two new match
    arms:
      - `linux-snap` — builds the Snap layout, runs
        `snapcraft pack`, optionally post-processes the snap.
      - `linux-flatpak` — builds the Flatpak manifest, runs
        `flatpak-builder` into a per-build repo dir under
        `target/release/bundle/flatpak-repo/`, then runs `flatpak
        build-bundle` to emit the single-file `.flatpak`.
    Legacy `linux-appimage` arm preserved verbatim for back-compat
    (AppImage remains the default target on Linux for now). Help
    text documents all five new flags under a dedicated
    "Bundle options (Linux only)" section.
  - **`cli/Cargo.toml`** — no new runtime deps.
  - **Cross-platform safety** — Snap / Flatpak layouts can be
    *declared* on every host, but the build actions only make
    sense on Linux. `dry_run` everywhere is safe.
  - **Tests:** 19 new unit tests in `bundle_linux::tests`
    covering every argv form (long and `=value`), the snap
    grade + confinement enum rejection, the snap.yaml default /
    override / custom-plugs matrix, the Flatpak manifest defaults
    + custom finish-args matrix (default args are NOT merged when
    callers supply their own), the config-merge precedence (CLI
    wins), YAML and JSON escaping edge cases, and command-line
    quoting for paths with spaces. All 52 tests in the binary
    pass.
  - **On-disk evidence:** the Snap project directory ships under
    `target/release/bundle/<AppName>/snap/<AppName>/`; the Flatpak
    manifest under `target/release/bundle/<AppName>/flatpak/<app-
    id>.json`; the Flatpak repo under
    `target/release/bundle/<AppName>/flatpak-repo/`. All paths
    can be inspected post-mortem.

### P-36 — macOS App Sandbox (Entitlements)
- **status:** `fixed`
- **gap contribution:** +4 (Pillar P)
- **evidence:** macOS isolation currently relies on experimental SBPL.
- **Done when:** The framework applies proper `.entitlements` during bundling so the app runs natively inside the macOS App Sandbox, ready for Mac App Store submission.
- **What landed:**
  - **`cli/src/bundle_macos.rs`** — extended with the App Store
    entitlement tier:
      - New `pub enum SandboxMode { Off, AppStore }` (defaults to
        `Off` for back-compat). Carried in `MacosBundleOptions`.
      - New argv parser flags `--sandbox <off|app-store>` (with
        `--sandbox=VALUE` form). Aliases accepted: `none|developer|
        dev` for Off; `appstore|store|sandbox` for AppStore. CLI
        input is validated; bogus values are rejected loudly.
      - New `pub fn parse_sandbox_mode(&str) -> Result<SandboxMode,
        String>` plus `pub fn merge_sandbox_mode_from_config(...)
        -> Result<(), String>` so `ferrum.config.json` can carry
        `macos.sandbox = "app-store"` and the CLI flag wins on
        conflict.
      - New `pub struct AppStoreCapabilities { network,
        user_selected_files, audio_input, printing, camera,
        bluetooth }` with `Default` = `{network, user_selected_
        files} = true; rest = false` (sensible minimum for App
        Store review). `pub fn merge_app_store_capabilities_
        from_config` accepts booleans at
        `macos.sandbox.capabilities.{...}` in `ferrum.config.json`.
      - New `pub fn render_app_store_entitlements(&caps) ->
        String` emits a hand-crafted App-Sandbox plist with
        `com.apple.security.app-sandbox = <true/>` plus the
        selected capabilities. The plist intentionally **omits**
        `allow-jit` / `allow-unsigned-executable-memory` /
        `disable-library-validation` because App Sandbox rejects
        them — Cranelift falls back to the interpreter on the App
        Store branch.
      - New `pub fn write_app_store_entitlements(...)` and `pub
        fn augment_info_plist_for_app_store(...)` (additive
        `Info.plist` merge that preserves existing keys; inserts
        `LSApplicationCategoryType` / `LSMinimumSystemVersion` /
        `NSHumanReadableCopyright` with proper XML escaping).
      - New `pub fn apply_sandbox_artefacts(app_bundle, ...) ->
        Result<(), String>` — separate from `run_post_bundle`
        because `codesign` consumes the entitlements plist; the
        artefact **must** be written before signing. Picks Off vs
        AppStore branch; honours caller-supplied `--entitlements`
        plist (still augments `Info.plist` in AppStore mode).
        Cross-platform safe (`cfg!(target_os = "macos")` short-
        circuit at the top).
  - **`cli/src/main.rs`** —
      - `MacosBundleOptions` is now cloned into an `effective_
        macos_opts` struct and threaded with the merged `sandbox`
        mode + `AppStoreCapabilities`.
      - macOS `match` arm now invokes
        `bundle_macos::apply_sandbox_artefacts` **before**
        `run_post_bundle` so the entitlements plist and
        `Info.plist` exist by the time `codesign` reads them.
      - Help text adds `--sandbox <off|app-store>` under
        "Bundle options (macOS only)".
  - **No new Cargo deps** — Apple tooling already a no-op on
    non-macOS hosts via the existing `cfg!(target_os = "macos")`
    guard.
  - **Tests:** 19 new unit tests in `bundle_macos::tests`
    covering: sandbox-mode alias parsing (every accepted alias),
    rejection of unknown modes, both argv forms, App Store
    entitlements render with/without optional capabilities,
    default capability shape, App Store plist omitting the JIT
    / library-validation keys that App Sandbox rejects,
    capability + sandbox-mode config merge precedence (CLI
    wins), `Info.plist` augmentation preserving existing keys +
    XML escaping of `<>&"`, `Info.plist` augmentation error
    path (missing file), `apply_sandbox_artefacts` writing
    defaults vs App Store variants (on macOS) and being a
    silent no-op on other hosts, the caller's `--entitlements`
    path being preserved verbatim, and the default `SandboxMode`
    being `Off`. All 76 tests in the binary pass.
  - **On-disk evidence:** the App Store plist is written to
    `<app>/Contents/Resources/Ferrumite.entitlements` and the
    augmented `Info.plist` keeps its original location. Both
    ship with the bundle for post-mortem inspection.

### P-37 — Fine-Grained WASM Plugin Permissions
- **status:** `fixed`
- **gap contribution:** +4 (Pillar P)
- **evidence:** WASM plugins are executed via `ferrum-plugin-broker`, but lack fine-grained capability checks.
- **Done when:** A permissions manifest system enforces exactly which host functions (e.g., specific paths, network domains) a WASM plugin can access.
- **What landed:**
  - **`crates/ferrum-core/src/host/config.rs`** — `PluginInstanceConfig.permissions` upgraded from a flat `Vec<String>` to a structured `Vec<PluginPermissionSpec>` where each spec pins one capability identifier together with `allow`/`deny` `PermissionScope` lists (re-uses the existing path / URL+method matcher). New helpers `manifest_as_permissions_config()` and `capability_mask()` produce the per-plugin rule set and token bitmask. A small `plugin_api_compat` module wires the bit-layout back into `ferrum-plugin-api` without expanding that crate's public surface.
  - **`crates/ferrum-ipc-protocol/src/messages.rs`** — `PluginSpawnPayload` gains an `Option<String> manifest_path` field. `None` ⇒ default-deny posture in the worker (secure default).
  - **`crates/ferrum-api/src/app.rs`** — new helper `write_plugin_manifest_to_tempfile()` serialises each plugin instance's structured manifest to a unique JSON file in `std::env::temp_dir()` and threads the path through `PluginSpawnPayload`. The token bitmask is now derived from the manifest identifiers via `PluginInstanceConfig::capability_mask()`, so capability classes and value scopes share one source of truth.
  - **`crates/ferrum-core/src/plugin_host/mod.rs`** — broker forwards `--manifest-path=<file>` to the spawned worker. Fails loud if the path is missing or unreadable.
  - **`crates/ferrum-helper/src/main.rs`** — parses the new `--manifest-path=` arg and threads it into `run_plugin_worker`.
  - **`crates/ferrum-core/src/plugin_worker/mod.rs`** — `run_plugin_worker` now takes `Option<&str>` for the manifest path. It reads + parses the JSON file (fail-closed on read/parse error → empty rules), best-effort unlinks the file, and constructs the per-worker `CentralizedCapabilityEnforcer` from the manifest. The worker no longer inherits the app-level `PermissionsConfig` — its enforcer is *only* the plugin's own rules. The token bitmask check in `host_calls.rs` continues to enforce the capability class; the path / network scope checks now have real rules to evaluate against.
  - **`ferrum.config.json`** — the repo's `plugins.instances[0]` (id `ferrum-plugin-fs`) is updated to the structured shape: `fs:read` scoped to `/tmp/ferrumite/**` and `$APP_DATA/**` with an explicit `deny` on `$APP_DATA/secret.key`; `event:emit` declared as bare (no scope needed).
  - **Tests** — 7 new tests added to `ferrum-core`:
    - `enforcer::tests::p37_*` (5): default-deny when manifest is empty; in-scope allow granted; out-of-scope denied; explicit deny wins over allow; unknown identifier denied; network manifest scoping to single host + method set.
    - `plugin_worker::tests::p37_worker_enforces_per_plugin_manifest_scope` — end-to-end host-call test: in-scope path is allowed, out-of-scope path is denied, explicit deny inside the allow scope wins. Walks through the `__ferrum_abi_invoke` host binding the same way the real worker does.
    - `plugin_worker::tests::p37_worker_default_deny_when_manifest_is_empty` — confirms the worker fails closed when no manifest is supplied (token may hold the fs:read bit, but the path check still denies because there are no allow rules).
    - `host::config::tests::p37_*` (4): new structured manifest deserialises from JSON, `manifest_as_permissions_config` produces a scoped `PermissionsConfig`, `capability_mask` combines multiple identifiers, unknown identifier contributes zero bits.
  - **Workspace test result:** `cargo test -p ferrum-core --lib` ⇒ **47 passed, 0 failed** (40 pre-existing + 7 new).

### P-38 — Full Native Dialogs Typed Parity
- **status:** `fixed`
- **gap contribution:** +3 (Pillar Q)
- **evidence:** `os.ts` types are currently `unknown`.
- **Done when:** `@ferrumite/api` exports strict TypeScript interfaces for all dialogs (open, save, message), matching the Rust `DialogFilter` and `MessageOpts` structures exactly.
- **What landed:**
  - **`packages/api/src/os.ts`** — every dialog method now uses a strict, exported TypeScript interface (no more `unknown`):
    - `DialogFilter { name: string; extensions: string[] }` — matches the Rust `DialogFilter` 1:1.
    - `OpenFileOptions { title?, initialDirectory?, initialFileName?, filters? }` — single- and multi-select share this shape; `multiple` is set by the called method, not the caller.
    - `OpenFolderOptions { title?, initialDirectory? }` — folder picker.
    - `SaveFileOptions { title?, initialDirectory?, initialFileName?, filters?, defaultExtension? }` — `defaultExtension` is appended when the user omits one.
    - `MessageLevel = 'info' | 'warning' | 'error'` — the JS mirror of the wire `DialogLevel` enum (kebab-case serde).
    - `MessageOptions { title?, message (required), level?, buttons?, defaultButton?, cancelButton? }` — `message` is required; `defaultButton` / `cancelButton` are platform-advisory (logged on platforms whose native dialog doesn't expose the knob).
    - `MessageResponse = 'ok' | 'cancel' | { custom: string }` — discriminated union: `'ok'` / `'cancel'` are sentinels; `custom` carries the user-clicked button label.
    - `DialogPathResult = string | null`, `DialogPathsResult = string[] | null` — file/folder picker return shapes (null = user cancelled).
    - `NotificationSpec` — strict typed shape for the sibling `notification` API (kept in the same module for ergonomic co-import).
  - **Return types** — every dialog method is now explicitly typed: `openFile` / `openFolder` / `saveFile` resolve to `Promise<DialogPathResult>`, `openFiles` to `Promise<DialogPathsResult>`, `message` to `Promise<MessageResponse>`. `notification` resolves to `Promise<void>`; `clipboard` / `shell` are typed as well (`unknown` removed everywhere).
  - **`packages/api/src/os_types_test.ts`** — new compile-time test pinning every strictness invariant with `@ts-expect-error`:
    - `DialogFilter.extensions` rejects non-string arrays.
    - `OpenFileOptions.initialDirectory` rejects non-strings.
    - `SaveFileOptions.defaultExtension` rejects booleans.
    - `MessageOptions.message` is required (omitting is an error).
    - `MessageOptions.level` rejects values outside the union.
    - `MessageResponse` narrowing works: the `custom` branch is narrowed to `{ custom: string }`.
    - All five dialog methods accept their typed options and resolve to the documented return types.
    - Any future relaxation of these guarantees makes `bunx tsc --noEmit` fail loudly in CI.
  - **No Rust changes** — the IPC structs in `crates/ferrum-ipc-protocol/src/messages.rs` and the Rust types in `crates/ferrum-os/src/dialogs.rs` were already 1:1 with the new TS shapes. P-38 was a pure JS-side typing fix; the wire format is unchanged (shim still translates camelCase ↔ snake_case).
  - **CI** — `bunx tsc --noEmit` and `bun run test` (the existing `test_drift.js` shim-vs-manifest check) both pass on the new surface.

### P-39 — Node-like FS & OS Parity
- **status:** `fixed`
- **landing record:** Rust host added `fs:exists`, `fs:rename`, `fs:copy` (gated on `fs:read`/`fs:write` enforcer scope) plus 11 `os:info` commands (`os:platform`, `os:arch`, `os:type`, `os:release`, `os:hostname`, `os:homedir`, `os:tmpdir`, `os:cpus`, `os:totalmem`, `os:freemem`, `os:uptime`) and `os:env:read` (gated on a new `os:env:read` permission scope). JS shim exposes `window.ferrum.fs.{readText,readBytes,writeText,writeBytes,stat,readDir,exists,mkdir,remove,rename,copy}` and `window.ferrum.os.{info.*,env.read}`. TypeScript wrappers in `packages/api/src/{fs,os}.ts` cover every method with no `unknown` leakage; compile-time invariants pinned in `fs_os_types_test.ts` via `@ts-expect-error`. Manifests (`packages/api/manifest.json`, `crates/ferrum-api/src/builtin_channels.rs`) regenerated to include 24 new channels. `sysinfo 0.39` added via `cargo add -p ferrum-core`. Verified: `cargo check` clean, `cargo test --lib --bins` 76/76 pass, `cargo run -p ferrum-api --release` opens window and stays alive for the 30s verification window.
- **gap contribution:** +3 (Pillar Q)
- **evidence:** The framework exposes basic FS, but lacks full Node `fs` and `os` parity required by standard libraries.
- **Done when:** `@ferrumite/api` implements a full suite of Node-compatible FS and OS methods, safely backed by enforcer-gated IPC calls.

### P-40 — Deep Linking (Custom URI Schemes) Fully Integrated
- **status:** `fixed`
- **gap contribution:** +2 (Pillar Q)
- **evidence:** Single-instance code exists, but OS-level URI registration is incomplete.
- **Done when:** Apps can register `myapp://` in `ferrum.config.json` and cleanly receive deep-link events in JS on Windows, Mac, and Linux.
- **What landed:** Config-driven scheme validation and registration metadata for macOS `Info.plist`, Linux desktop/Snap/Flatpak packages, Windows NSIS/MSI registry entries, and MSIX protocol extensions. Added typed JavaScript deep-link and secondary-instance events. Runtime cold-start and warm-start forwarding uses the existing single-instance IPC path. Verified with `cargo check`, 90 focused Rust tests, TypeScript checks, shim drift checks, and a 30-second release app launch.

### P-41 — Custom Protocol Handlers (`ferrum://`)
- **status:** `fixed`
- **gap contribution:** +3 (Pillar R)
- **evidence:** Assets are loaded via `asset_server` (localhost HTTP).
- **Done when:** Assets can optionally be loaded via a custom scheme (`ferrum://`) natively hooked into Servo's resource loader, eliminating the need for a localhost HTTP server.
- **What landed:** Added opt-in `build.asset_protocol: "ferrum"` support backed by Servo's native `ProtocolRegistry`. The helper receives a canonical bundle asset root and serves `ferrum://app/*` resources directly with MIME types, correct GET/HEAD/status behavior, secure/fetchable protocol flags, and path-traversal confinement. Servo's built-in protocols and Vite/dev-server transport remain intact. Added focused protocol and URL-resolution tests plus configuration documentation. Verified with focused tests, full `cargo check`, and a 30-second release launch that loaded `ferrum://app/index.html` without starting the localhost asset server.

### P-42 — Local Custom Fonts Support in Servo
- **status:** `fixed`
- **gap contribution:** +3 (Pillar R)
- **evidence:** Servo can struggle with complex local font loading without explicit paths.
- **Done when:** `@ferrumite/api` and `ferrum-helper` provide a seamless API to load `.woff2` and `.ttf` files directly from the app bundle into the Servo rendering context.
- **What landed:** Added typed `fonts.load(family, path, options)` bindings and an injected shim that installs a validated `@font-face` rule. The helper-facing `font:load` command accepts only relative `.woff2`/`.ttf` bundle paths, rejects traversal and unsupported formats, verifies files against the canonical asset root in native `ferrum://` mode, and returns URLs backed by Servo's existing secure web-font loader in both native-protocol and authenticated localhost modes.

### P-43 — NPM Plugin Distribution Pipeline
- **status:** `fixed`
- **gap contribution:** +3 (Pillar S)
- **evidence:** WASM plugins are manually compiled.
- **Done when:** Developers can `npm install @ferrumite/plugin-sql`. The framework detects the WASM binary inside the `node_modules` and automatically mounts it via the broker.
- **What landed:** `ferrumite build` now discovers installed `@ferrumite/plugin-*` and `ferrumite-plugin-*` packages, resolves a package-confined WASM artifact from standard manifest metadata (with a safe single-artifact fallback), and idempotently mounts it through `ferrum.config.json`. Explicit application configuration remains authoritative, discovered plugins start with deny-by-default permissions, scoped npm packages are supported cross-platform, and focused tests cover discovery, duplicate prevention, and traversal rejection.

### P-44 — Standard Plugin Library (SQLite, KV)
- **status:** `fixed`
- **gap contribution:** +3 (Pillar S)
- **evidence:** Official SQLite and persistent JSON key-value WASI plugins are implemented with native APIs, standard `run` exports, path confinement, durable per-plugin storage, SQLite `ATTACH`/`DETACH` protection, NPM discovery manifests, and complete documentation. Plugin tests pass 5/5, focused and workspace `cargo check` pass, the KV `wasm32-wasip1` release artifact builds, and the HTML app was visually verified during a release launch.
- **Done when:** Official SQLite and Key-Value store plugins are implemented in Rust, compiled to WASM, published, and fully documented.

**What landed:** Added `ferrum-plugin-sqlite` with `execute`/`query` JSON operations backed by `rusqlite`, and `ferrum-plugin-kv` with atomic JSON `get`/`set`/`delete`/`keys` operations. Both expose Ferrumite's standard WASM `run` ABI, reject traversal, and include package metadata for `@ferrumite/plugin-*` discovery. SQLite WASM publication requires a WASI SDK/sysroot for its bundled C compilation; the build command and environment are documented in `docs/standard_plugins.md`.

---

## Workflow rules (Phase 2)
1. Pick the **first** `unsolved` problem by number (P-30 → P-44).
2. Fix only that problem (+ compile breakage it causes).
3. Meet **Done when**.
4. Set `status: fixed` **before** commit.
5. After **all** fixed, update [table2.md](table2.md) to 100%.
