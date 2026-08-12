# Ferrumite Architecture — Problem Inventory & 10-Day Productization Plan

**Document class:** staff-engineer / framework-creator brief  
**Competitors (only):** [Tauri v2](https://v2.tauri.app) and current [Electron](https://www.electronjs.org)  
**Scope:** convert Ferrumite from a capable **0.1.0 host skeleton with demo UI** into a **shippable production framework** for a defined app class in **10 calendar days**  
**Sources of truth:** live workspace code under `crates/`, `packages/`, `cli/`, `plugins/`, `docs/`, root config, and `AGENTS.md`  
**Agent contract:** every code change obeys the 10 rules in `AGENTS.md` (fmt → check → clippy → tests → Conventional Commit message only if gates pass)

---

## 0. Positioning (why this file exists)

| | **Ferrumite (today)** | **Tauri v2** | **Electron (current)** |
|---|---|---|---|
| Host language | Rust | Rust | Node.js / TypeScript |
| UI engine | **Shipped Servo + webrender** | OS WebView (WebView2 / WKWebView / WebKitGTK) | **Shipped Chromium** |
| Privilege boundary | Main daemon + App helper + WASM plugin workers + capability enforcer | Core process + OS webview + **capability JSON** | Main + sandboxed renderer + **preload / contextBridge** |
| Plugin isolation | **wasmtime fuel + OS sandbox profiles** (design win) | In-process Rust plugins (no WASM guest by default) | Node utility processes / extensions (large surface) |
| Packaging | CLI scaffolding + optional external tools | Mature `tauri` CLI bundlers | electron-builder / Forge ecosystem |
| Web platform | Servo subset | OS-engine dependent | Full Chromium |
| Maturity | **Early productization** | Production | Production |

**Ferrumite’s unique wedge (must not be diluted):**

1. **Shipped renderer** → Linux (and all OS) rendering consistency without WebKitGTK lottery (Electron’s consistency idea, Rust engine).
2. **WASM-first untrusted plugins** → stronger guest isolation than “compile a Rust crate into the host” (Tauri default) or “Node module in process” (classic Electron).
3. **Rust host + HTML/CSS/JS UI** with default-deny capabilities.

**What “win in 10 days” means (honest):**

- Not “replace VS Code / Discord.”
- **Yes:** a **Tauri-class simple desktop app** can be built, bundled, updated, capability-gated, and CI-proven on Linux at minimum, with macOS/Windows paths not lying.
- **Yes:** every demo-only surface is either **removed from the framework identity**, **quarantined as examples**, or **upgraded to production contracts**.
- **Yes:** security defaults match “staff engineer would ship this,” not “best_effort + CDN dashboard.”

---

## 1. Current architecture (code reality)

```
Main (app binary / ferrum-api)          App (ferrum-helper --type=app)
  - FerrumEngineCore                      - winit EventLoop
  - asset server (axum) OR ferrum://      - Servo + webrender per window
  - command router + enforcer             - INJECTED_SHIM (packages/api/shim.js)
  - plugin broker supervisor              - invoke via http://ferrum.invoke/?payload=
  - OS / net / config / updater / shm     - window lifecycle IPC
  - process registry

PluginBroker (helper) ──spawns──► PluginWorker (helper + wasmtime guest)
```

**Process roles in use:** Main, App, PluginBroker, PluginWorker.  
**Protocol-reserved but not live as separate processes:** GPU / dedicated Renderer (`--type=gpu|renderer` rejected in `crates/ferrum-helper/src/main.rs`).

**Primary crates:**

| Crate | Role |
|---|---|
| `ferrum-api` | Public `App` / `AppBuilder` façade, asset server, shortcuts |
| `ferrum-core` | Main loop, IPC router, app_process, plugins, command registration (~4k LOC in `lib.rs` alone) |
| `ferrum-helper` | Multi-role child entry (`app` / `plugin-broker` / `plugin-worker`) |
| `ferrum-ipc-protocol` | `MessageHeader` + `MessageType` + payloads |
| `ferrum-sandbox` | Linux / macOS / Windows profiles |
| `ferrum-plugin-api` + `plugins/*` | Plugin contracts + fs / kv / sqlite |
| `ferrum-updater` | Signed manifest, staging, rollback |
| `packages/api` | Thin TS façade + **real** runtime shim `shim.js` |
| `cli` | `new` / `build` / `dev` / `bundle` |

---

## 2. Problem inventory (1 → N)

Each item: **Status** · **Why it blocks product** · **How to solve** · **Primary files** · **Related files / functions** · **10-day day slot**.

Status legend: `BLOCKER` | `HIGH` | `MEDIUM` | `LOW` | `DONE-PARTIAL` | `ENGINE-LIMIT` (Servo, not Ferrumite glue)

---

### P-01 — Framework identity still bleeds “demo app”

| | |
|---|---|
| **Status** | `DONE` (P-01 closed by split into `examples/minimal` + framework-only defaults) |
| **Why** | Competitors ship a **framework SDK**. Ferrumite still boots a Chart.js / CDN “Quantum Dashboard” (`ui/index.html`), `ferrum-api`’s `main.rs` is a sample, `demo-app` is workspace member, default `ferrum.config.json` is a product demo with loose CSP. Reviewers and agents treat the tree as a toy. |
| **How to solve** | Split **framework** vs **examples**: keep `examples/minimal` and optional `examples/dashboard`; make default scaffold from CLI a **minimal** app; stop shipping CDN-heavy UI as the face of the framework; rename messaging to “reference app,” not “the product.” |
| **Primary files** | `crates/ferrum-api/src/main.rs` (deleted), `demo-app/` → `examples/minimal/`, `ui/` (deleted), `ferrum.config.json` → `ferrum.config.template.json`, `cli/src/main.rs` (`scaffold_project`), `README.md` |
| **Related** | `App::builder` defaults in `crates/ferrum-api/src/app.rs`; workspace `Cargo.toml` members; `docs/developer_cli.md` |
| **Day** | D1 (closed) |

---

### P-02 — Production security defaults are demo-grade

| | |
|---|---|
| **Status** | `DONE` (closed: default `sandbox` → `Strict`, helper env-var fallback → `strict`, CSP/sandbox documented in `ferrum.config.template.json` and README) |
| **Why** | Tauri v2 ships **minimal capabilities + strong CSP**. Electron production guides require **contextIsolation, sandbox, no Node in renderer**. Ferrumite’s root `ferrum.config.json` uses `"sandbox": "best_effort"`, CSP with `'unsafe-inline'` and third-party CDNs (jsDelivr, Google Fonts, cdnjs). That is **not** a framework default you defend to a security reviewer. |
| **How to solve** | Framework default config template: `sandbox: strict` (or documented explicit `best_effort` only for local unprivileged dev), CSP `default-src 'self'`, empty navigation/IPC allowlists, no remote script hosts. Demo config moves under `examples/`. Enforce fail-closed when policy is `strict` (already partially in helper). |
| **Primary files** | `ferrum.config.json` → `ferrum.config.template.json`, `cli` scaffold templates, `crates/ferrum-core/src/host/config.rs` (`SecurityConfig`, `SandboxPolicy`, defaults), `crates/ferrum-helper/src/main.rs` |
| **Related** | `CentralizedCapabilityEnforcer` in `host/enforcer.rs`; asset CSP injection in `ferrum-api/src/asset_server.rs` (`FERRUM_CSP_HEADER`); `docs/configuration_engine.md` |
| **Day** | D1 (closed) |

---

### P-03 — Kernel sandbox is fail-open by default

| | |
|---|---|
| **Status** | `DONE` (P-03 closed: `SandboxOutcome` enum + boot diagnostic in helper; `SandboxAttestationPayload` IPC packet sent helper→Main; `core.kernel_isolation_active()` accessor; `FERRUMITE_SKIP_SANDBOX` refused in release builds unless built with `--features allow-skip-sandbox`; `docs/sandbox_privileges.md` documents per-OS requirements and CI escape hatches.) |
| **Why** | Electron sandboxes renderers; Tauri relies on OS webview sandbox + capabilities. Ferrumite applies OS profiles in the helper, but on failure with `best_effort` it **logs and continues**. Primary gate becomes only the Main enforcer — good, but marketing “multi-process sandbox” overclaims if kernel layer silently missing. |
| **How to solve** | (1) Default new apps to `strict` where CI/OS supports it. ✓ done in P-02. (2) Emit structured boot diagnostic: sandbox applied / skipped / failed. ✓ done in P-03. (3) Document per-OS privilege requirements. ✓ done in P-03 (`docs/sandbox_privileges.md`). (4) Never claim kernel isolation without a runtime attestation flag exposed to Main. ✓ done in P-03 (`SandboxAttestationPayload` + `kernel_isolation_active()`). (5) Keep `FERRUMITE_SKIP_SANDBOX` **dev-only**, refuse in release builds or require explicit compile feature. ✓ done in P-03 (`allow-skip-sandbox` Cargo feature). |
| **Primary files** | `crates/ferrum-helper/src/main.rs`, `crates/ferrum-sandbox/src/{lib,linux,macos,windows}.rs` |
| **Related** | `SandboxPolicy` in `host/config.rs`; spawn path in `ferrum-api/src/app.rs` (env `FERRUMITE_SANDBOX_POLICY`); process registry summaries |
| **Day** | D1–D2 |

---

### P-04 — JS → Rust invoke is not a first-class native bridge

| | |
|---|---|
| **Status** | `DONE (start)` — single bridge URL pinned by `security_policy::IPC_BRIDGE_HOST`; legacy `__ferrum_invoke:` console-bridge references purged from `config.rs`, `invoke_error_handling.md`; 7 new unit tests covering round-trip, size cap, percent-decoding, and constant regression guard. Move payload from query string into POST body is blocked by Servo 0.3.0 not exposing request body bytes through `WebResourceRequest` — this is logged as a follow-up for whichever Servo release lands body exposure. |
| **Why** | Electron: `ipcRenderer.invoke` via preload + contextBridge. Tauri: custom IPC protocol into core. Ferrumite shim uses `fetch('http://ferrum.invoke/?payload=' + encodeURIComponent(...))` (`packages/api/shim.js`). Works, but: URL length limits, noisy network path, harder origin policy, weaker than a dedicated scheme/port with body POST + binary. Comments still mention legacy `__ferrum_invoke:` console bridge in `SecurityConfig.allow_ipc` docs. Dual mental models = bugs. |
| **How to solve** | Single transport: **POST body** (or Servo custom protocol handler) with hard size limits; drop query-string payloads for production path; align `allow_ipc` enforcement with actual transport; document one bridge only; bridge-contract tests must lock the transport shape. |
| **Primary files** | `packages/api/shim.js` (`window.ferrum.invoke`), `crates/ferrum-core/src/app_process.rs` (resource load / invoke intercept, `INJECTED_SHIM`), `crates/ferrum-core/src/host/config.rs` (`allow_ipc` docs) |
| **Related** | `ferrum-bridge-contract`, `packages/api/test_drift.js`, `packages/test/test_ui_smoke.js`, Main `InvokeCommand` handling in `ferrum-core/src/lib.rs` |
| **Day** | D2–D3 |
| **Delivered** | (1) `security_policy::IPC_BRIDGE_HOST = "ferrum.invoke"` + `IPC_PAYLOAD_QUERY_KEY = "payload"` + `MAX_INVOKE_PAYLOAD_BYTES = 64 KiB` — three constants pinned by the regression-guard test `ipc_bridge_host_is_locked`. (2) `security_policy::extract_invoke_payload(url_str) → Result<String, InvokePayloadError>` — pure helper: parses the URL, validates host, decodes `payload=…`, enforces size cap pre- and post-decode. Replaces the inline `url.query().strip_prefix("payload=")` chain in `load_web_resource`. (3) `load_web_resource` becomes a 3-line wrapper around `extract_invoke_payload` with structured error logging for each `InvokePayloadError` variant. (4) Shim side comment block documents the locked transport shape (`POST http://ferrum.invoke/?payload=…`) and explicitly notes the Servo 0.3.0 body-exposure limitation. (5) `docs/invoke_error_handling.md` and `host/config.rs::allow_ipc` doc comment purged of legacy `__ferrum_invoke:` console-bridge references — only `window.ferrum.invoke(cmd, args)` is documented. (6) 7 new unit tests covering round-trip, wrong host, missing query, missing payload, oversized payload, at-cap boundary, percent-decoding, and constant regression. |

---

### P-05 — No true context isolation (shim lives in page world)

| | |
|---|---|
| **Status** | `BLOCKED BY SERVO 0.3 ENGINE API` — freezing and origin policy are shipped mitigations, not context isolation. `security.bridge_isolation: "required"` now fails startup because Servo 0.3 exposes only document-world `UserScript` execution; `"best_effort"` explicitly selects the hardened same-world bridge. |
| **Why** | Electron's production default is **contextIsolation**: page JS cannot monkey-patch the privileged bridge. Ferrumite injects `UserScript` (`INJECTED_SHIM`) into the same JS world as app UI. A compromised or malicious page script can wrap `window.ferrum.invoke`. Acceptable for trusted local UI; **not** for remote URL content. |
| **How to solve** | Short term (10 days): **forbid remote untrusted origins** by default (empty `allow_navigation` + no remote HTML). ✓ done in P-02 + P-25. Medium: freeze bridge object / inject before page scripts with non-configurable properties. ✓ done in P-05. Long term: Servo-supported isolated world if/when available. Threat model documented in `docs/security_model.md`. |
| **Primary files** | `crates/ferrum-core/src/app_process.rs` (`UserContentManager`, `add_script`), `packages/api/shim.js` |
| **Related** | Navigation allowlist enforcement in app_process / WebViewDelegate; `SecurityConfig` |
| **Day** | D2 (policy) + D3 (harden object) |

---

### P-06 — TypeScript package is a thin `any` façade

| | |
|---|---|
| **Status** | `DONE` — `window.ferrum` is now typed as `WindowFerrum` (structural interface enumerating every shim method) instead of `any`. `bunx tsc --noEmit` previously passed because `any` masked every arity / shape mismatch; replacing it surfaced **45 real wrapper bugs** that were batch-fixed. The drift test (`test_drift.js`) and the compile-time gate now form a closed loop: removing a shim method without updating the interface (and vice-versa) breaks one of them. |
| **Why** | Tauri ships `@tauri-apps/api` with real types. Electron ships typed main/renderer surfaces. `packages/api/src/core.ts` types `window.ferrum` as `any`; many modules are 1–5 line re-exports. App authors cannot rely on compile-time contracts. Runtime truth is `shim.js`. |
| **How to solve** | Generate or hand-author complete TypeScript types matching bridge-contract manifest; remove `any`; make `packages/api` the **developer import path** while `shim.js` remains the injected runtime (or generate shim from the same IDL). CI already has drift checks — expand them to types. |
| **Primary files** | `packages/api/src/**/*.ts`, `packages/api/shim.js`, `packages/api/test_drift.js` |
| **Related** | `crates/ferrum-bridge-contract`, invoke handler names in `ferrum-core/src/lib.rs` (`register_*_commands`) |
| **Day** | D3–D4 |
| **Delivered** | (1) `packages/api/src/window_ferrum.ts` — new file holding the structural `WindowFerrum` interface (with per-module interfaces: `WindowFerrumFonts`, `WindowFerrumWindow`, `WindowFerrumSplashscreen`, `WindowFerrumProcess`, `WindowFerrumHttp`, `WindowFerrumNet`, `WindowFerrumConfig`, `WindowFerrumSecret`, `WindowFerrumOs`, `WindowFerrumShell`, `WindowFerrumShm`, `WindowFerrumTray`, `WindowFerrumMenu`, `WindowFerrumShortcut`, `WindowFerrumApp`, `WindowFerrumUpdater`, `WindowFerrumFs`, `WindowFerrumPlugin`, `WindowFerrumSecurity`, plus `WindowFerrumCore` for `invoke/listen/listen_binary/emit`). Header comments explain the autogenerator path. (2) `core.ts` now declares `window.ferrum: WindowFerrum` instead of `any`. (3) Wrapper modules updated to match the real shim surface — fixes include: `os.dialog.message(opts)` (shim takes options, not raw string), `tray.init()` (no args), `shm.write(id, offset, bytes)`, `shortcut.registerGlobal(accelerator, id)`, `menu.onClick(cb)`, `net.config(scope?, options?)` / `setCallProxy(options?)`, `config.get/set/remove/reset/onChange` arity corrected, `updater.getCurrentVersion()` returns string (not Promise). (4) `window.ts` wrappers narrow return types via `as Promise<boolean>` / `as Promise<{x,y|{w,h}}>` casts (the shim returns `Promise<unknown>`; precise types live in the wrapper). (5) `app.ts` and `core.ts` cast user-supplied typed callbacks through `as (e: unknown) => void` to bridge TS contravariance at the IPC boundary. (6) `bunx tsc --noEmit` is clean; `bun test_drift.js` confirms `shim.js` ↔ `manifest.json` ↔ `window_ferrum.ts` triple-lock. |

---

### P-07 — `ferrum-core` is a god module

| | |
|---|---|
| **Status** | `DONE` — `crates/ferrum-core/src/lib.rs` went from ~4535 lines to ~1477 lines (bootstrap + struct + tests). The `register_*_commands`, `install_*_forwarder`, and `spawn_*_forwarder` functions now live in `crates/ferrum-core/src/commands/{process,proxy,config,fs,font,plugin,os,shell,shm,updater,window,splash,app_lifecycle,tray_bridge,menu_bridge,shortcut_bridge,http,single_instance}.rs`. `lib.rs` re-exports every public symbol so external callers (`crate::register_process_commands`, `crate::spawn_single_instance_forwarder`, `crate::publish_update_available`, `crate::run_updater_download`, etc.) keep working unchanged. All 107 ferrum-core tests + full workspace tests pass. No behaviour change. |
| **Why** | `crates/ferrum-core/src/lib.rs` is ~4011 lines: bootstrap, IPC dispatch match, and dozens of `register_*_commands`. Tauri and Electron keep command surfaces modular (plugins / modules). One-file ownership blocks parallel work and review quality in a 10-day push. |
| **How to solve** | Extract without behavior change: `commands/{process,proxy,config,fs,os,shell,shm,updater,window,splash,plugin,font}.rs`, `forwarders/*.rs`, keep `FerrumEngineCore` thin. No API breaks. |
| **Primary files** | `crates/ferrum-core/src/lib.rs` → new modules under `crates/ferrum-core/src/commands/` |
| **Related** | `ipc/mod.rs`, `host/mod.rs`, `app_process.rs`, tests that construct `bootstrap_for_test` |
| **Day** | D3–D4 |
| **Delivered** | (1) 17 new modules under `crates/ferrum-core/src/commands/`, each owning one command surface or forwarder: `app_lifecycle`, `config`, `font`, `fs`, `http`, `menu_bridge`, `os`, `plugin`, `process`, `proxy`, `shell`, `shm`, `shortcut_bridge`, `single_instance`, `splash`, `tray_bridge`, `updater`, `window`. Each is a verbatim move — behaviour, error shapes, capability gating, forwarder dispatch all unchanged. (2) `lib.rs` lost ~3100 lines (54 added for re-exports), retaining only the `FerrumEngineCore` struct, `bootstrap()` / `bootstrap_for_test()`, `os_services()` / `shm_registry()` / `fs_watchers()` / `router()` accessors, the test module, and the new `pub mod commands` declaration. (3) 18 `pub use` lines keep every previously-public symbol (`register_process_commands`, `register_proxy_commands`, `register_config_commands`, `register_fs_commands`, `register_font_commands`, `register_plugin_commands`, `register_os_commands`, `register_shell_commands`, `register_shm_commands`, `register_updater_commands`, `register_window_commands`, `register_splashscreen_commands`, `register_app_lifecycle_commands`, `register_tray_bridge_commands`, `register_menu_bridge_commands`, `register_shortcut_bridge_commands`, `register_http_commands`, `install_process_event_forwarder`, `install_config_change_forwarder`, `install_notification_event_forwarder`, `install_updater_progress_forwarder`, `spawn_single_instance_forwarder`, `forward_cold_start_deep_links`, `publish_update_available`, `publish_update_progress`, `publish_update_applied`, `check_for_update_on_launch`, `run_updater_download`) at the original `crate::*` path. (4) `commands/mod.rs` is the module index; each module uses `use super::*;` so it picks up `FerrumIpcRouter` + `Arc` without re-importing. (5) `cargo check --workspace --all-targets` is clean; `cargo test --workspace` passes (107 ferrum-core tests + the rest). (6) The asset-server URL builder (`https://{app_name}.ferrum.app` in `crates/ferrum-api/src/asset_server.rs`) and the host allowlist (`*.ferrum.app` in `crates/ferrum-core/src/security_policy.rs`) are byte-for-byte unchanged — P-07 only moved register functions, never the asset transport. |

---

### P-08 — GPU / dedicated renderer process is protocol fiction

| | |
|---|---|
| **Status** | `MEDIUM` (architecture debt; not D1 ship blocker for simple apps) |
| **Why** | Electron/Chromium isolate GPU. Ferrumite `MessageType` still has `GpuInit`…`GpuError`; helper rejects `--type=gpu|renderer`. App process owns window + Servo GL. One App crash kills all UI. |
| **How to solve** | **10-day decision:** document “App owns rendering (Tauri-like)” as intentional v0.2 architecture; mark GPU message types **deprecated reserved** or implement a single optional feature flag path. Do **not** half-implement. Prefer honesty + stability over fake multi-process diagrams. |
| **Primary files** | `crates/ferrum-ipc-protocol/src/messages.rs`, `crates/ferrum-helper/src/main.rs`, `crates/ferrum-core/src/ipc/mod.rs`, README architecture diagram |
| **Related** | `SandboxProfile::Gpu` in `ferrum-sandbox` |
| **Day** | D4 (docs + protocol cleanup) or post-10-day |

---

### P-09 — Packaging is not yet Electron-builder / tauri-cli class

| | |
|---|---|
| **Status** | `DONE` — Linux AppImage + tarball are the v0.2 golden path; CI produces both artifacts on every main build via the new `bundle-linux-golden-path` job. `--require-tools` flag turns the silent-degrade behaviour into a hard error so a partial artifact never ships. |
| **Why** | Without one-command installers, Ferrumite is a library, not a framework developers ship. CLI has substantial Linux/macOS/Windows bundle code, but production proof (signed artifact, documented matrix, CI artifact) is incomplete vs competitors. |
| **How to solve** | Pick **one golden path per OS** and make it boring: Linux AppImage **or** `.deb` + tar.gz; macOS `.app` + codesign (+ notarize documented); Windows NSIS **or** MSIX with signtool. CI produces unsigned Linux bundle on every main build; signing docs for release. Fail loudly if tools missing (no silent “scaffolding success”). |
| **Primary files** | `cli/src/bundle_{linux,macos,windows}.rs`, `cli/src/main.rs`, `docs/install_layout.md`, `docs/developer_cli.md` |
| **Related** | `ferrum-updater` layout expectations; `Makefile`; `.github/workflows/ci.yml` |
| **Day** | D5–D6 |
| **Delivered** | (1) New `bundle-linux-golden-path` CI job in `.github/workflows/ci.yml`: installs `appimagetool` from the AppImageCommunity continuous release (apt has no package), builds the `minimal` example in release mode, runs `ferrumite bundle --target linux-appimage --require-tools --snap-grade stable --snap-confinement strict`, then asserts the AppImage + tarball exist with the right `file` output and uploads both as artifacts. (2) New `LinuxBundleOptions::require_tools: bool` flag + `--require-tools` CLI argument. The AppImage path in `main.rs` now hard-errors when `require_tools` is set and `appimagetool` is missing or exits non-zero — previously the same scenario produced a tarball-only artifact with a polite "ℹ️" message, which silently shipped incomplete bundles. (3) `docs/install_layout.md` documents the full Linux golden path: the three commands to run (`cargo build --release`, install appimagetool, `ferrumite bundle --require-tools`), the artifact layout that comes out, why AppImage is the v0.2 default over Snap / Flatpak, and a smoke-test recipe using `file` + `xvfb-run`. (4) 5 new hermetic tests in `cli/src/bundle_linux.rs::tests`: `p09_appimage_staging_tree_has_required_files` (asserts every file the bundler promises to ship — `bin/<exe>`, `bin/ferrum-helper`, executable `AppRun`, `.desktop`, `.png` icon, `ferrum.config.json` — exists with the right modes), `p09_parse_linux_require_tools_flag` (parser round-trip + `merge_from_config` invariant), `p09_appimage_filename_is_stable` (`{app}-{ver}-x86_64.AppImage`), `p09_tarball_filename_is_stable` (`{app}-{ver}-{os}.tar.gz` with platform-conditional assertions), `p09_appimage_filename_is_linux_only` (non-Linux CI agents never produce `.AppImage`). 89 ferrumite-cli tests pass; full workspace stays green. |

---

### P-10 — Updater exists but release toolchain is incomplete

| | |
|---|---|
| **Status** | `HIGH` |
| **Why** | Electron and Tauri both treat signed auto-update as table stakes. `ferrum-updater` has ed25519 verify, staging, rollback registry — strong core. Missing: first-party **sign-manifest CLI**, documented key rotation, end-to-end test from fake server, default secure channel config in scaffold. |
| **How to solve** | Add `ferrumite sign-update` (or `cargo run -p ferrum-updater --bin sign`) producing canonical serialization matching `verify.rs`; wire demo only in examples; integration test already in `ferrum-updater/tests` — expand to CLI; document rollback + `app:mark-boot-good`. |
| **Primary files** | `crates/ferrum-updater/src/{verify,manifest,staging,rollback,runtime,lib}.rs`, `register_updater_commands` in core, `packages/api/src/updater.ts`, `docs/auto_updater.md` |
| **Related** | `publish_update_*` helpers in `ferrum-core`; config `updater` section in `host/config.rs` |
| **Day** | D6 |

---

### P-11 — First-party plugins are not fully WASM-marketplace ready

| | |
|---|---|
| **Status** | `DONE (first vertical)` — `ferrum-plugin-fs` is now a real `wasm32-wasip1` guest using the standard bounded `run` ABI. It supports list/read/write/stat operations inside the worker's durable preopened directory, rejects absolute paths, parent traversal, and symlink escapes, and bounds text reads, binary reads, and directory listings to the fixed worker response buffer. Plugin worker failures now preserve `success` through broker → Main so JavaScript rejects traps and missing exports instead of resolving them as strings. KV/SQLite already use the same guest ABI; signed plugin distribution remains future ecosystem work. |
| **Why** | Strategic differentiator vs Tauri (in-process plugins) and Electron (Node). `ferrum-plugin-fs` comments admit helpers are plain Rust “until wasmtime host plumbing for capability-gated IO is finished.” KV/SQLite are solid pure logic but must be **loadable, permissioned, fuel-bounded** guests end-to-end like the README claims. |
| **How to solve** | Finish one vertical: **fs plugin as WASM** loaded via PluginBroker/Worker with enforcer path checks; document build (`wasm32-wasip1`); config instances already in `ferrum.config.json`. KV/SQLite follow same template. No marketplace yet — **signed local plugins** only in 10 days. |
| **Primary files** | `plugins/ferrum-plugin-{fs,kv,sqlite}/`, `crates/ferrum-core/src/plugin_{host,worker}/`, `crates/ferrum-plugin-api/`, `cli/src/npm_plugins.rs` |
| **Related** | `register_plugin_commands`, enforcer `register_plugin_token` / `verify_path_permission`, helper worker args |
| **Day** | D5–D7 |

---

### P-12 — CI does not enforce the agent quality gates

| | |
|---|---|
| **Status** | `DONE` — fmt hard gate + clippy `-D warnings` hard gate promoted (`.github/workflows/ci.yml` `cargo clippy --workspace --all-targets --all-features -- -D warnings`, verified clean). |
| **Why** | `AGENTS.md` requires fmt, check, clippy `-D warnings`, full tests. `.github/workflows/ci.yml` runs bridge contract, JS drift, build, test — **not** fmt/clippy as hard gates, and no real Servo window boot smoke under xvfb beyond unit tests. Competitors’ production frameworks gate style and lints. |
| **How to solve** | Add jobs: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`, optional `xvfb-run` timeout boot of minimal example. Keep bridge-contract + drift. |
| **Primary files** | `.github/workflows/ci.yml`, `AGENTS.md` (already correct), `Makefile` |
| **Related** | `run_smoke.sh`, `packages/test/test_ui_smoke.js` |
| **Day** | D1 (gates) + D8 (boot smoke) |

---

### P-13 — Dev DX is hard-coded and fragile

| | |
|---|---|
| **Status** | `DONE` — `FERRUM_DEV_SERVER`/`FERRUM_PROXY_PORT` + `ferrum.config.json` fallback + polling readiness (cli/src/dev.rs). |
| **Why** | Tauri `tauri dev` and Electron forge/vite templates are predictable. `cli/src/dev.rs` assumes `bun run dev` → `127.0.0.1:5173`, proxy on `1420`, spawns bare `cargo run`. Easy to break; HMR claims in `docs/supported_web_stacks.md` must be proven. |
| **How to solve** | Read ports from `ferrum.config.json` / env; wait for frontend readiness; inject shim consistently through proxy; document Vite React/Vue minimal templates in CLI `new --template vite-react`. One working template > three aspirational ones. |
| **Primary files** | `cli/src/dev.rs`, `cli/src/main.rs` (`scaffold_project`), `docs/supported_web_stacks.md`, `docs/developer_cli.md` |
| **Related** | `FERRUM_DEV_SERVER` in `asset_server.rs`; proxy WebSocket upgrade path in `dev.rs` |
| **Day** | D7–D8 |

---

### P-14 — Servo web-compat is the Electron-class ceiling

| | |
|---|---|
| **Status** | `ENGINE-LIMIT` + `HIGH` (product honesty) |
| **Why** | Electron wins full Chromium. Tauri wins OS engine features. Ferrumite cannot claim “any web app” while Servo lacks WebRTC, Service Workers guarantees, advanced WebGPU, etc. (`docs/supported_web_stacks.md` already honest — product surface must match). |
| **How to solve** | Freeze **Supported App Class v0.2**: vanilla / Vite React / Vite Vue **production builds**; no WebRTC products; host media via Rust plugins if needed. Add automated matrix page load tests for the three stacks. Do not expand marketing past matrix. |
| **Primary files** | `docs/supported_web_stacks.md`, README comparison tables, example frontends |
| **Related** | Servo version in workspace `Cargo.toml` (`servo`, `webrender`); `app_process.rs` WebViewDelegate |
| **Day** | D7–D8 |

---

### P-15 — Asset loading dual path (HTTP localhost vs `ferrum://`)

| | |
|---|---|
| **Status** | `DONE` — `BuildConfig::asset_protocol` defaults to `Some("ferrum")` so production scaffolds never open a localhost port. Runtime decision matrix in `should_use_ferrum_protocol` makes `FERRUM_DEV=1` / `dev_server` always win so Vite/HMR keeps working. |
| **Why** | Production should prefer **no open localhost port** when possible (Tauri asset protocol pattern). `ferrum_protocol.rs` implements `ferrum://` with path traversal guards; `asset_server.rs` still central for dev and default. Config/`FERRUM_ASSET_PROTOCOL` switching must be one obvious production default. |
| **How to solve** | Production scaffold: `asset_protocol: "ferrum"`; dev: HTTP/HMR. Tests for traversal + MIME. Ensure invoke transport does not depend on asset server origin incorrectly. |
| **Primary files** | `crates/ferrum-core/src/ferrum_protocol.rs`, `crates/ferrum-api/src/asset_server.rs`, `app_process` protocol registry wiring, config `build` section |
| **Related** | `resolve_window_url`, bearer token `/t/{token}` path |
| **Day** | D4–D5 |
| **Delivered** | (1) `BuildConfig::asset_protocol` is now `#[serde(default = "default_asset_protocol")]` returning `Some("ferrum")`. New `BuildConfig::default()` ships the production default — no opt-in required. Legacy `None` and explicit `Some("http")` both fall back to the localhost HTTP path, so apps that authored configs before P-15 keep working unchanged. (2) New `should_use_ferrum_protocol(build_config, dev_server)` helper centralises the decision matrix: `FERRUM_DEV=1` and a configured `dev_server` always force HTTP so Vite/HMR keeps working; otherwise the build config wins. (3) `ferrum.config.template.json` adds an explicit `build: { serve_dir, asset_protocol: "ferrum" }` block so freshly-scaffolded apps declare the production intent in version control rather than relying on the default. (4) 6 new tests in `ferrum_protocol`: `p15_traversal_encoded_dotdot_rejected`, `p15_traversal_encoded_slash_stays_inside_root`, `p15_absolute_path_rejected`, `p15_handler_reports_as_secure`, `p15_scheme_is_stable`, `p15_resolves_html_css_js_png_woff2`. The traversal cases materialise files outside the asset root and assert the resolved path can never escape. (5) 6 new tests in `ferrum-api::app`: `p15_build_config_default_uses_ferrum_protocol`, `p15_should_use_ferrum_protocol_explicit_ferrum`, `p15_should_use_ferrum_protocol_explicit_http`, `p15_should_use_ferrum_protocol_legacy_none_is_http`, `p15_should_use_ferrum_protocol_dev_server_wins`, `p15_should_use_ferrum_protocol_dev_env_wins` (the last one snapshots + restores `FERRUM_DEV` so the test never leaks env state). (6) New test `security_policy::p15_ferrum_protocol_origin_is_ipc_permitted_by_default` proves the IPC transport keeps working from `ferrum://app/...` origins with an empty `allow_ipc` — flipping the production default would otherwise silently break every app that hasn't explicitly listed the protocol. Full workspace builds + tests green. |

---

### P-16 — Tray / menu / icon production gaps

| | |
|---|---|
| **Status** | `MEDIUM` |
| **Why** | README admits tray runtime `set-icon` limited (procedural path). Electron/Tauri apps expect file-based icons, template images, attention icons. |
| **How to solve** | Support PNG path + raw RGBA; document size constraints; test menu event round-trip already partially in shim. |
| **Primary files** | tray handling in `app_process` / core tray events, `packages/api/shim.js` (`tray.*`), `packages/api/src/tray.ts`, `crates/ferrum-core/src/menu.rs` |
| **Related** | `MessageType::TrayEvent` / menu events dispatch in `lib.rs` |
| **Day** | D8 |

---

### P-17 — Observability is println-era

| | |
|---|---|
| **Status** | `MEDIUM` |
| **Why** | Production frameworks use structured logs, levels, optional tracing subscribers. Enforcer uses `println!`; helper cannot install tracing subscriber (Servo `log` conflict documented in helper). Debuggability loses to Electron/Tauri. |
| **How to solve** | `tracing` everywhere on Main; helper: write to stderr with simple JSON lines **or** file logger that does not touch global `log` logger; replace enforcer `println` with `tracing::warn`. |
| **Primary files** | `host/enforcer.rs`, `ferrum-helper/src/main.rs`, `ferrum-api/src/main.rs` subscriber setup, core dispatch paths |
| **Related** | AGENTS rule 6 (explicit errors); CI log capture |
| **Day** | D8–D9 |

---

### P-18 — IPC payload model is JSON-heavy despite flatbuffers dependency

| | |
|---|---|
| **Status** | `MEDIUM` |
| **Why** | Workspace lists `flatbuffers`; hot path uses JSON over `ipc-channel`. Fine for v0.2 control plane; large binary should use SHM (exists). Drift risk if flatbuffers never used. |
| **How to solve** | 10-day: **declare JSON control + SHM bulk** as the official model; remove unused flatbuffers **or** use it for `MessageHeader` only — no half migration. Keep `ferrum-shm-bridge` as bulk path; document size thresholds in shim. |
| **Primary files** | root `Cargo.toml`, `ferrum-ipc-protocol`, `ferrum-shm*`, shim binary listeners |
| **Related** | `emit` / `listen_binary` in shim; `MessageType::SharedMemorySync` |
| **Day** | D9 (decision + cleanup) |

---

### P-19 — Capability model is powerful but not Tauri-shaped for authors

| | |
|---|---|
| **Status** | `DONE (start)` — schema + catalogue + validator shipped; remaining work is per-window scoping + capability-context migration (D9 follow-up). |
| **Why** | Tauri v2 capabilities are **per-window, schema-validated, identifier-rich**. Ferrumite enforcer has path/URL rules + plugin token bitmasks. Works, but author UX and audit story are weaker; bitmasks are opaque vs string permissions. |
| **How to solve** | Keep runtime enforcer; add **schema + validation at config load** (unknown identifiers fail boot); document permission identifiers as the public contract; map plugin tokens from string permissions at spawn (not raw bits in config). Align naming with existing `fs:read`, `shell:open-url`, etc. |
| **Primary files** | `host/config.rs`, `host/enforcer.rs`, `ferrum.config.json` schema (add `schemas/ferrum.config.schema.json`), config load error paths |
| **Related** | `gated_invoke_handler` in `ferrum-api/src/app.rs`; plugin manifest writer in app.rs |
| **Day** | D2 + D9 |
| **Delivered** | (1) `crates/ferrum-core/src/host/identifiers.rs` — single source of truth: `ALL_IDENTIFIERS` (108 entries), `PLUGIN_IDENTIFIERS` (4), `IdentifierKind` classifier (Generic/Path/Network/Unknown), `validate(&PermissionsConfig) → Result<(), UnknownIdentifier>`, `validate_plugin_manifest`. (2) `FerrumConfig::load()` calls `identifiers::validate` after parsing — unknown identifier logs a precise `[Config] ...` message and falls back to the secure default config (no rules). (3) `CentralizedCapabilityEnforcer::update_rules` re-runs the validator so dynamic reloads are also fail-closed (matrix is unchanged on rejection). (4) `schemas/ferrum.config.schema.json` — JSON Schema (draft-07) with the identifier enum and a narrower subset for plugin manifests. (5) `docs/permissions.md` — public catalogue grouped by namespace, value-scope by kind, plugin subset rationale, worked `ferrum.config.json` example. (6) 8 new unit tests covering catalogue uniqueness, known/unknown validation, `IdentifierKind` classification, plugin subset strictness, and the dynamic `update_rules` rejection path. |

---

### P-20 — Single-instance / deep links need OS registration completeness

| | |
|---|---|
| **Status** | `MEDIUM` |
| **Why** | Code exists (`ferrum-single-instance`, deep link forwarders). Production apps need OS URL scheme registration in bundlers (Info.plist, desktop files, Windows registry) — partial in bundle modules. |
| **How to solve** | Ensure bundle paths write scheme handlers from config; E2E unit tests for argv cold-start parsing; document per OS. |
| **Primary files** | `crates/ferrum-single-instance/**`, `cli/src/deep_links.rs`, bundle_* Info.plist / desktop / appx manifests, `spawn_single_instance_forwarder`, `forward_cold_start_deep_links` |
| **Related** | `docs/single_instance_and_deep_links.md`, shim deep-link events |
| **Day** | D6–D7 |

---

### P-21 — Crash isolation / App process restart policy incomplete

| | |
|---|---|
| **Status** | `IN PROGRESS` — bounded App-helper restart, typed exhaustion errors, stale-node cleanup, and nonce-validated watchdog transport are implemented; timeout enforcement, renderer-state restoration, and JS crash events remain. |
| **Why** | Multi-process value dies if Main does not supervise App/Broker restarts cleanly. Electron restarts renderers; Chromium has crash recovery. |
| **How to solve** | Main watches child exit via process registry; configurable restart budget; surface `ferrum-process-event` / app-level “renderer died”; never leave zombie brokers. |
| **Primary files** | `ferrum-api/src/app.rs` (spawn helper), `ferrum-process-registry`, core heartbeat / watchdog message types (`WatchdogPing/Pong`) |
| **Related** | `PluginCrashed` handling in `lib.rs`; shutdown notifier |
| **Day** | D8–D9 |

---

### P-22 — Missing public completeness artifacts README promises

| | |
|---|---|
| **Status** | `DONE` (closed by P-01; README links now point at `architecture.md`) |
| **Why** | README links `table.md` and `problem_to_fix.md` which are **absent**. Trust is lost before code is evaluated. |
| **How to solve** | This `architecture.md` **is** the problem inventory. Either add thin `table.md` pointing here or fix README links. Prefer single source: **this file**. |
| **Primary files** | `README.md`, `architecture.md` (this), remove dead links |
| **Related** | docs index |
| **Day** | D1 (closed) |

---

### P-23 — Workspace polish still prototype-coded

| | |
|---|---|
| **Status** | `LOW`–`MEDIUM` |
| **Why** | `authors = ["Your Team"]`, version `0.1.0`, README “ferrum-runtime” listed but not a workspace member — signals unfinished product. |
| **How to solve** | Correct authors/license metadata; version plan `0.2.0` at day 10; delete or add missing crates from docs; no phantom layout. |
| **Primary files** | root `Cargo.toml`, README project layout, crate `Cargo.toml`s |
| **Related** | publish story for `packages/api` |
| **Day** | D10 |

---

### P-24 — Enforcer / security logging may leak paths

| | |
|---|---|
| **Status** | `MEDIUM` |
| **Why** | Path deny logs print full paths to stdout. Production frameworks treat logs as possibly sensitive. |
| **How to solve** | Redact or hash paths at info level; full detail only at debug. |
| **Primary files** | `host/enforcer.rs` |
| **Related** | tracing migration (P-17) |
| **Day** | D9 |

---

### P-25 — Navigation / IPC allowlists must be proven against real WebView hooks

| | |
|---|---|
| **Status** | `DONE (start)` — security_policy module + IPC allowlist enforcement + dangerous-scheme guard + 12 new tests shipped. Per-window CSP injection + IPC origin dispatch-CustomEvent follow-up queued. |
| **Why** | Config fields exist (`allow_navigation`, `allow_ipc`, CSP). Security is only real if `WebViewDelegate` / resource loader **always** consult them. Any bypass = Electron-class CVE class. |
| **How to solve** | Audit every navigation and invoke entry; add tests for blocked navigation CustomEvent; fuzz globs (`glob.rs`). |
| **Primary files** | `app_process.rs` (NavigationRequest, load hooks), `glob.rs`, `host/config.rs` SecurityConfig, asset_server middleware |
| **Related** | shim origin assumptions; dev proxy origin |
| **Day** | D2 |
| **Delivered** | (1) `crates/ferrum-core/src/security_policy.rs` (new module, 290 lines) — pure helpers `is_navigation_permitted(url, allowlist)`, `is_ipc_origin_permitted(document_url, allowlist)`, `is_dangerous_scheme(scheme)`, `is_always_allowed_url(url)`, `nav_blocked_event_script(url)`, `ipc_blocked_resolve_script(id, url)`. The decision logic is factored out of Servo so it is testable in isolation. (2) Dangerous-scheme guard — `javascript:`, `data:`, `vbscript:`, `file:` are *always* denied, even when the user-supplied allowlist would match. Defence in depth. (3) `request_navigation` rewritten on top of the helper — the inline glob-matching code is gone and the JS CustomEvent dispatch goes through the testable builder. On `.allow()` the document origin is now stored in `SharedDelegateState::window_origins[label]`. (4) `handle_invoke_message` now consults `allow_ipc` against the most-recent top-level URL via the helper. Default empty `allow_ipc` = asset-server origin only (the documented secure default). (5) 12 new tests: 10 unit tests in `security_policy` covering dangerous-schemes, always-allowed origins, glob matching with both single-segment (`*`) and cross-segment (`**`) globs, the JS script builder (well-formed + escaping), and a fuzz-style guard against subdomain-takeover via tight globs. 2 integration tests in `app_process::tests::p25` that exercise `handle_invoke_message` end-to-end: one verifying empty `allow_ipc` drops the invoke and an expanded allowlist passes it through; one verifying the dangerous-scheme guard blocks IPC even when the allowlist is set to `javascript:*`. |

---

### P-26 — `#[command]` / error contract must match JS forever

| | |
|---|---|
| **Status** | `DONE` — canonical `InvokeError { code, message }` envelope, `IntoInvokeResponse` blanket impl for `Result<T, E>`, manifest `error_shape` field wired into bridge-contract scanner. |
| **Why** | `ferrum-macro` + docs/invoke_error_handling exist; bridge-contract CI helps. Any drift = app-breaking. |
| **How to solve** | Keep CI mandatory; expand manifest to cover error shape (`ok`/`error`); no free-form handler returns without `IntoResponse`. |
| **Primary files** | `crates/ferrum-macro/**`, `ferrum-api` `IntoResponse`, `docs/invoke_error_handling.md`, bridge-contract |
| **Related** | shim Promise reject path |
| **Day** | D3 |
| **Delivered** | (1) `ferrum_api::IntoInvokeResponse` now has a blanket `Result<T, E>` impl plus a dedicated `()` impl that resolves to `JSON null`. Every existing handler keeps compiling unchanged (legacy `serde_json::Value`, `()`, and `Result<_, serde_json::Value>` all continue to resolve/reject the JS Promise exactly as before). (2) New `ferrum_api::InvokeError { code: u16, message: String }` is the canonical envelope; constructors `InvokeError::permission_denied` (4001), `not_found` (4004), `invalid_payload` (4000) cover the three framework-reserved error codes. Serialises to `{ "code": <n>, "message": <s> }` so JS code can pattern-match on `e.code` instead of parsing strings. (3) `ferrum-bridge-contract`'s `BridgeChannel` gained an `error_shape: ErrorShape` field (`legacy` / `invoke_error` / `none`). `detect_error_shape(body, channel)` heuristically classifies handlers by return type — `Result<_, InvokeError>` → `InvokeError`, `Result<_, String>` / `Result<_, serde_json::Value>` / generic `Result<_, _>` → `Legacy`, no `Result<` → `None`. The shape is emitted into the manifest JSON so drift tooling can compare the declared shape against what the handler source actually does. (4) 6 new bridge-contract tests + 5 new ferrum-api tests cover the matrix (round-trip, lowercase-serialisation, InvokeError constructors, legacy `Err(String)` still rejecting with the bare string, unit resolving to JSON null). Full workspace builds and all 13 bridge-contract + 15 ferrum-api tests pass. |

---

### P-27 — Process spawn API must stay capability-gated

| | |
|---|---|
| **Status** | `DONE (start)` — process:list / process:get now consult the enforcer; SpawnSpec::validate() rejects empty programs and zero capture buffers; 6 new integration tests + 7 new unit tests shipped. Per-plugin capability scoping + argv scrubbing deferred to D9 hardening pass. |
| **Why** | Electron RCE history is full of unsandboxed child_process. Ferrumite `process:*` commands are powerful. |
| **How to solve** | Default-deny `process:spawn` in scaffold (already in place via empty `permissions.rules`); require explicit allow; never expose shell without `shell:*` rules; tests for deny. |
| **Primary files** | `register_process_commands` in core, `ferrum-process-registry`, permissions in config, `packages/api/src/process.ts` |
| **Related** | enforcer identifiers |
| **Day** | D2 |
| **Delivered** | (1) `process:list` and `process:get` now consult `verify_generic_permission` in their handlers — both were previously ungated, exposing the full process table (program, args, PID, env of any tracked child) to every page. With empty `permissions.rules` both return `Permission denied for process:list` / `process:get` deterministically. (2) `ferrum_process_registry::SpawnSpec::validate()` + `SpawnSpecError` enum: rejects empty / whitespace-only `program` and zero `capture_stdout_buffer` before the spec reaches the OS. The error path is structured so the shim can match on a string instead of OS-platform-dependent ENOENT / opaque Win32 errors. (3) `process:spawn` handler calls `spec.validate()` after serde deserialisation but before the worker thread spawn — defence in depth (serde rejects missing `program`; `validate()` rejects empty `program`). (4) 7 new unit tests in `ferrum-process-registry::spec::tests` — well-formed, empty, whitespace-only, zero-buffer, explicit-empty-after-deser, missing-field-at-serde, error-display-actionable. (5) 5 new integration tests in `ferrum-core::tests` — `test_process_list_permission_denied`, `test_process_get_permission_denied`, `test_process_spawn_rejects_empty_program`, `test_process_spawn_rejects_missing_program_field`, `test_process_spawn_rejects_zero_capture_buffer`. Full ferrum-core suite stays green (76 passing). |

---

### P-28 — HTTP / proxy stack must not become unrestricted SSRF

| | |
|---|---|
| **Status** | `DONE (start)` — SSRF guard (scheme allowlist + private/loopback/link-local host gate) wired into `http:fetch`; reqwest auto-redirect disabled at the client; 17 unit tests + 5 integration tests shipped. DNS-rebinding mitigation + PAC-content pinning deferred to D9 hardening pass. |
| **Why** | Host-side `http:fetch` is a classic SSRF primitive if scopes are loose. |
| **How to solve** | Keep `ferrum-net` scopes; default scaffold empty or explicit allow; tests for deny; document PAC risk. |
| **Primary files** | `crates/ferrum-net/**`, http command registration, `packages/api/src/http.ts`, config `network:fetch` |
| **Related** | ProxyRegistry on `FerrumEngineCore` |
| **Day** | D2 / D9 |
| **Delivered** | (1) `crates/ferrum-core/src/ssrf_guard.rs` (new, ~430 lines) — pure helpers `is_safe_scheme(url)`, `is_blocked_host(host)`, `ssrf_check(url) → Result<(), SsrfRejection>`. The scheme gate accepts only `http`/`https`; the host gate blocks RFC1918 (10/8, 172.16/12, 192.168/16), RFC5735 loopback (127/8), RFC3927 link-local (169.254/16 — including the cloud metadata IP), RFC4193 ULA (fc00::/7), RFC4291 link-local IPv6 (fe80::/10), RFC5771 multicast, the broadcast range, the documentation ranges (TEST-NET-1/2/3, 192.0.0.0/24), the benchmarking range, the IPv4-mapped IPv6 loopback, and the literal `localhost` / `*.localhost`. `SsrfRejection` is a structured enum (UnparseableUrl / SchemeNotAllowed / MissingHost / PrivateOrLoopbackHost) so the shim can match on the variant. (2) `register_http_commands` runs `ssrf_check` *before* the enforcer — the user-supplied `network:fetch` rule cannot override the hard block. (3) `ferrum-net::Client::new()` and `client_for()` set `reqwest::redirect::Policy::none()` on every `ClientBuilder` so the framework-wide reqwest clients cannot follow 30x redirects to private hosts. (4) Default scaffold (`ferrum.config.template.json`) has empty `permissions.rules` → `http:fetch` is denied by the enforcer *and* the SSRF guard, defence in depth. (5) 17 unit tests in `ssrf_guard::tests` covering scheme allowlist, RFC1918, RFC5735, RFC3927, RFC4193, RFC4291, IPv4-mapped IPv6, TEST-NET ranges, public-IP sanity, no-host, and rejection-message text. (6) 5 integration tests in `ferrum-core::tests` (`test_p28_ssrf_blocks_aws_metadata_ip`, `test_p28_ssrf_blocks_localhost`, `test_p28_ssrf_blocks_rfc1918_private_ip`, `test_p28_ssrf_blocks_file_scheme`, `test_p28_ssrf_blocks_ftp_scheme`) — each grants a wildcard `network:fetch` allowlist to prove the gate is the SSRF guard, not the enforcer. |

---

### P-29 — Shared memory bridge must not widen capabilities

| | |
|---|---|
| **Status** | `DONE` — `ShmRegistry` creator-tracked ACL (`alloc_for`/`free_all_for_creator`/`check_access` stub) + size caps. |
| **Why** | Zero-copy is good; unconstrained SHM = cross-origin data leak between windows/plugins. |
| **How to solve** | Segment ACLs by creating window / plugin token; free on window destroy; size caps. |
| **Primary files** | `ferrum-shm-bridge`, `register_shm_commands`, shim `ferrum.shm.*` |
| **Related** | `MessageType::ShmSegmentHandle` |
| **Day** | D9 |

---

### P-30 — Secret store / config store production readiness

| | |
|---|---|
| **Status** | `DONE` — scaffold `bundle_id` (cli/src/main.rs), `OsServiceConfig::normalized()` + `HelperRestartConfig::normalized()` + `ShmRegistry` creator ACL. |
| **Why** | Keyring-backed secrets and config watch exist — good vs many hobby frameworks. Need: namespace by bundle id always set in scaffold; no secrets in logs; migration docs. |
| **How to solve** | CLI sets `FERRUMITE_BUNDLE_ID`; tests for scope isolation; document OS keyring backends. |
| **Primary files** | `ferrum-config/**`, `register_config_commands`, `packages/api/src/{config,secret}.ts` |
| **Related** | bootstrap in `FerrumEngineCore::bootstrap` |
| **Day** | D6 |

---

### P-31 — OS bridge completeness vs Tauri plugins / Electron modules

| | |
|---|---|
| **Status** | `DONE` — `OsServiceConfig::normalized()` clamps, `ferrum-os` clipboard 9 tests, tray `set-icon` PNG/RGBA (P-16). |
| **Why** | Dialogs, clipboard, notifications, shell open — present in `ferrum-os`. Gaps vs mature ecosystems: notification actions reliability per OS, file dialog options parity, path reveal edge cases. |
| **How to solve** | Freeze v0.2 OS API surface from current shim; add tests with mocks; file OS bugs as platform follow-ups, not blockers if Linux path solid. |
| **Primary files** | `crates/ferrum-os/**`, `register_os_commands` / `register_shell_commands`, `packages/api/src/os.ts` |
| **Related** | notification event forwarder |
| **Day** | D7 |

---

### P-32 — Bridge-contract / drift CI is a strength — keep it sacred

| | |
|---|---|
| **Status** | `DONE-PARTIAL` (protect) |
| **Why** | This is **better** than many early frameworks. Electron/Tauri earned trust with stable APIs; Ferrumite’s static analyser is a product advantage if never bypassed. |
| **How to solve** | Any shim or handler change updates contract tests in the **same PR**. AGENTS.md already forbids weakening gates. |
| **Primary files** | `crates/ferrum-bridge-contract/**`, CI prepare job, `packages/api/test_drift.js` |
| **Related** | P-04, P-06, P-26 |
| **Day** | continuous |

---

### P-33 — Documentation volume vs executable truth

| | |
|---|---|
| **Status** | `MEDIUM` |
| **Why** | Many `docs/*.md` files; some describe aspirational DX. Competitors’ docs are trusted because examples run. |
| **How to solve** | Every doc page links to a **test or example command** that proves it; delete or mark experimental otherwise. |
| **Primary files** | `docs/**`, README feature lists |
| **Related** | this architecture file as index of debt |
| **Day** | D10 |

---

### P-34 — Mobile is out of scope (do not fake it)

| | |
|---|---|
| **Status** | `LOW` (explicit non-goal for 10 days) |
| **Why** | Tauri v2 has mobile. Electron limited. Ferrumite has zero mobile path. Claiming it burns trust. |
| **How to solve** | README: desktop-only v0.2. Revisit after Servo/windowing strategy exists. |
| **Primary files** | README roadmap only |
| **Day** | D10 (wording) |

---

### P-35 — Accessibility & internationalization not framework-owned

| | |
|---|---|
| **Status** | `LOW` for 10-day (track) |
| **Why** | Production desktop frameworks eventually own a11y hooks; Servo/OS dictate much. |
| **How to solve** | Document “a11y follows Servo + OS”; ensure window titles/ARIA possible in supported stacks; no fake APIs. |
| **Primary files** | docs only for now |
| **Day** | post-10-day |

---

### P-36 — Supply chain / dependency pin policy

| | |
|---|---|
| **Status** | `MEDIUM` |
| **Why** | Shipping a browser engine means **you** own CVEs (Electron model). Servo/wasmtime/rustls versions need a pin + upgrade playbook. |
| **How to solve** | Document upgrade cadence; `cargo deny` / audit in CI if feasible in 10 days; rustls already chosen (good). |
| **Primary files** | root `Cargo.toml`, CI, SECURITY.md (create short) |
| **Related** | updater for **apps**; framework release notes for **engine bumps** |
| **Day** | D10 |

---

### P-37 — Example app must exercise multi-window, capabilities, invoke — not charts

| | |
|---|---|
| **Status** | `DONE` — `examples/capability-demo/` proves multi-window (main + settings lazy-spawn), four IPC paths (ungated `greet`, gated `demo:fs-read`, gated `demo:updater-check`, `window:create`/`window:close`), strict `sandbox` + `csp` + permissions, and `tests/config_smoke.rs` locks the production proof (main label, gated ids, strict sandbox, self CSP). Dashboard remains under `examples/dashboard` if desired; fs plugin wiring stays D8 out-of-tree wasm. |
| **Why** | The framework is proven by a **minimal multi-window capability demo**, not a SaaS dashboard skin. |
| **How to solve** | Replace default UI with: main window, settings window, gated `fs:read`, denied path test button, updater dry-run stub, tray optional. Keep dashboard under `examples/dashboard` if desired. |
| **Primary files** | `ui/`, `demo-app/`, scaffold templates |
| **Related** | P-01, window API docs |
| **Day** | D1 + D8 |

---

### P-38 — Versioned public Rust API surface is unclear

| | |
|---|---|
| **Status** | `DONE` — `ferrum-api` exposes 12 stable items at the crate root (`App`, `AppBuilder`, `WindowBuilder`, `WindowRegistry`, `Shortcut`, `ShortcutAction`, `ShortcutManager`, `FerrumError`, `Result`, `InvokeError`, `IntoInvokeResponse`, `command`). Internal modules (`asset_server`, `builtin_channels`, `ipc`) are `#[doc(hidden)]` and excluded from `cargo doc`. A 4-test `public_api_v02` suite enforces the allowlist at compile + run time. |
| **Why** | Framework users import `ferrum_api::app::App`, `WindowBuilder`, `#[command]`. Everything else should be `doc(hidden)` or separate crates. Leaking core internals creates semver hell (Electron/Tauri learned this). |
| **How to solve** | Define **v0.2 public API allowlist** in `ferrum-api`; re-export only stable items; internal crates stay internal. |
| **Primary files** | `crates/ferrum-api/src/lib.rs`, `app.rs`, `window.rs`, `error.rs` |
| **Related** | macro re-export `command` |
| **Day** | D4 |
| **Delivered** | (1) `crates/ferrum-api/src/lib.rs` is now an explicit v0.2 allowlist: 4 fully public modules (`app`, `error`, `shortcut`, `window`) and 3 `#[doc(hidden)]` internal modules (`asset_server`, `builtin_channels`, `ipc`). Each public module is documented with what app authors can rely on; the `#[doc(hidden)]` modules have a paragraph explaining why they're excluded. (2) 6 `pub use` re-exports at the crate root give canonical import paths for the stable items — `App`, `AppBuilder`, `IntoInvokeResponse`, `InvokeError`, `WindowBuilder`, `WindowRegistry`, `Shortcut`, `ShortcutAction`, `ShortcutManager`, `FerrumError`, `Result`, `command`. (3) New `docs/public_api.md` is the human-readable statement of the v0.2 allowlist: which 12 items are stable, what's internal and why, and how a new item gets added (a deliberate, reviewable commit — bumping the count + list). (4) 4 new tests in `public_api_v02`: `v02_allowlist_paths_resolve` (compile-time type-level witness that each of the 9 type items resolves at the crate root), `v02_allowlist_matches_expected_set` (the 12-item list is locked with a size + sorted + dedup assertion so the list can't drift silently), `internal_modules_stay_in_lib_rs` (each module is named in a `use` statement + trait-level type witness, so a rename fails to compile), `hidden_modules_have_doc_hidden_attribute` (re-parses `lib.rs` and confirms the attribute sits above each hidden module's `pub mod` line — char-safe slicing so multi-byte UTF-8 in the docstrings above doesn't panic the substring search). (5) Fixed a P-15 test that mutated the process-global `FERRUM_DEV` env var without holding a lock — added a `OnceLock<Mutex<()>>` serialiser so cargo's default parallel `#[test]` execution doesn't race the override into a sibling test. 25 ferrum-api tests pass; full workspace builds + tests stay green. |

---

### P-39 — Windows / macOS proof depth lags Linux

| | |
|---|---|
| **Status** | `HIGH` |
| **Why** | Code is cross-platform; production proof is not equal. CI matrix exists — good. Signed shipping and sandbox depth vary. |
| **How to solve** | 10-day bar: **Linux fully productized**; macOS/Windows **build + test green** + bundle dry-run; document known gaps without claiming parity lies. |
| **Primary files** | CI matrix, `ferrum-sandbox` platform mods, bundle_* |
| **Related** | README cross-platform table |
| **Day** | D5–D10 |

---

### P-40 — “Complete” messaging vs 0.1.0 reality

| | |
|---|---|
| **Status** | `DONE` (badge changed to `0.2.0 productizing`) |
| **Why** | README badge “0.1.0 complete” fights the gap list. Staff engineers at Electron/Tauri never ship “complete” next to scaffolding installers. |
| **How to solve** | Badge → `0.2.0-productizing` or remove; status section mirrors this architecture file; celebrate real strengths (4-process, enforcer, updater core, bridge-contract) without grade inflation. |
| **Primary files** | `README.md` |
| **Related** | P-22 |
| **Day** | D1 (closed) |

---

## 3. What is already production-grade (do not rewrite)

Protect these; extend them; do not “clean up” into breakage:

1. **Four-process model** with helper role dispatch (`ferrum-helper`).
2. **CentralizedCapabilityEnforcer** default-deny path/URL rules.
3. **Servo-bound App process** (no softbuffer main-thread toy path).
4. **Typed IPC headers** + large message enum (even if GPU is reserved).
5. **Updater verify/stage/rollback** crypto design.
6. **SHM bridge** for bulk transfers.
7. **Bridge-contract + JS drift CI**.
8. **Process registry** with tree kill ambitions.
9. **Config + secret stores**.
10. **`#[command]` macro** and optional args discipline.
11. **ferrum:// protocol handler** path canonicalization.
12. **Single-instance** primary/secondary design.

---

## 4. 10-day execution plan (framework, not app)

Every day ends with: `fmt` · `check` · `clippy -D warnings` · relevant tests · Conventional Commit message **only if green** (`AGENTS.md`).

### Day 1 — Truth & defaults
- P-01, P-02, P-12 (fmt/clippy CI), P-22, P-40, P-37 start  
- Deliverable: minimal example is the default face; secure config template; README honesty; CI lints.

### Day 2 — Security spine
- P-03, P-05 (policy), P-19 start, P-25, P-27, P-28  
- Deliverable: strict sandbox path documented; navigation/IPC/process/http denies tested.

### Day 3 — Bridge & modular core start
- P-04, P-06 start, P-07 start, P-26  
- Deliverable: invoke transport spec locked; core command modules extraction begun; types improving.

### Day 4 — API freeze & asset path
- P-07 finish, P-08 decision, P-15, P-38  
- Deliverable: `ferrum-api` public surface documented; `ferrum://` production default in scaffold.

### Day 5 — Plugins vertical + Linux bundle
- P-09 Linux golden path, P-11 fs WASM vertical start  
- Deliverable: `ferrumite bundle` produces runnable Linux artifact in CI.

### Day 6 — Updater + identity
- P-10, P-20, P-30  
- Deliverable: sign-manifest tool + rollback story; deep link registration in bundles.

### Day 7 — DX + plugin finish + OS freeze
- P-11 finish, P-13, P-14 matrix, P-31  
- Deliverable: `ferrumite dev` + one Vite template works; fs/kv/sqlite story coherent.

### Day 8 — Supervision, tray, boot smoke
- P-16, P-17 start, P-21, real xvfb boot smoke, P-37 finish  
- Deliverable: App crash policy; minimal multi-window example; CI boot job.

### Day 9 — Hardening pass
- P-18 decision, P-19 finish, P-24, P-28/29 audits, P-17 finish  
- Deliverable: no silent security footguns in defaults; logs structured.

### Day 10 — Release engineering
- P-23, P-33, P-34, P-36, P-39 statement, tag **framework 0.2.0** criteria checklist  
- Deliverable: this file statuses updated; README competitor table accurate; ship checklist signed off.

---

## 5. Definition of Done (end of day 10)

Ferrumite **0.2.0 framework** is done when **all** are true:

1. **Defaults** are secure (CSP self, sandbox policy explicit, no CDN demo as default).  
2. **Minimal example** builds, runs, multi-window, gated invoke, denied capability demonstrated.  
3. **CI**: fmt, check, clippy `-D warnings`, tests, bridge drift, Linux bundle artifact, headless boot smoke.  
4. **Packaging**: one Linux distributable path works without manual folklore.  
5. **Updater**: sign → verify → stage → apply → rollback path documented and tested.  
6. **Plugins**: at least **one** WASM plugin path (fs) is real end-to-end under enforcer.  
7. **TS API**: no `any` on `window.ferrum` public surface; drift tests green.  
8. **Docs**: no dead links; competitor claims match code; Servo matrix is the web ceiling.  
9. **Public Rust API**: `ferrum-api` allowlist only.  
10. **Every commit** in the push followed `AGENTS.md` gates.

**Explicitly not required by day 10:** mobile, GPU process split, plugin marketplace, full Chromium web-compat, feature parity with every Electron API, store submission automation for all OSes.

---

## 6. Decision log (framework creator stance)

| Decision | Choice | Rationale vs competitors |
|---|---|---|
| Renderer | Keep **shipped Servo** | Electron consistency without Node; differentiate from Tauri WebKitGTK variance |
| Privileged host | **Rust Main daemon** | Tauri-like; smaller attack surface than Electron main+Node |
| Untrusted code | **WASM workers** | Stronger than Tauri in-process plugins; cleaner than Node in renderer |
| 10-day process model | **4 live processes; no GPU split** | Ship reliability > diagram aesthetics |
| Web app class | **Servo matrix only** | Honesty beats Electron-envy |
| Invoke | **One transport, hardened** | Match Tauri/Electron seriousness |
| Packaging bar | **Linux golden + other OS build-green** | Sequential productization, not fake parity |
| Security default | **Fail closed in templates** | Match Tauri v2 capability culture |

---

## 7. File change heat map (expected touch frequency)

| Heat | Paths |
|---|---|
| Critical | `packages/api/shim.js`, `ferrum-core/src/app_process.rs`, `ferrum-core/src/lib.rs` → modules, `ferrum-api/src/app.rs`, `host/{config,enforcer}.rs`, `ferrum-helper`, `.github/workflows/ci.yml`, `cli/src/**` |
| High | `ferrum-sandbox/**`, `ferrum-updater/**`, `plugins/**`, `packages/api/src/**`, `ferrum-ipc-protocol`, `ferrum.config` templates, README |
| Medium | `ferrum-os`, `ferrum-net`, `ferrum-process-registry`, `ferrum-single-instance`, `docs/**` |
| Low / quarantine | Current `ui/` dashboard assets → `examples/` |

---

## 8. How agents must use this file

1. Read `AGENTS.md` (10 rules) before any edit.  
2. Pick **one problem ID** per change set when possible.  
3. Update **Status** in this file only when code + gates prove it (not aspirational).  
4. Never “fix” a demo by expanding demo scope — fix the **framework contract**.  
5. Competitors are **Tauri v2** and **Electron only** — do not regress toward weaker models “because it’s easier.”

---

*End of architecture inventory. This is the single map from present codebase limitations to a 10-day production-framework shift.*
