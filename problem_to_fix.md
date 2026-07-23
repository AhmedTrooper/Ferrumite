# problem_to_fix.md — Closed gap list to 95–100% (Electron / Tauri desktop class)

> **Contract (read this before scoring again)**  
> 1. This file is the **only** authoritative list of remaining work for **“95–100% complete to tackle Electron & Tauri as a desktop app framework.”**  
> 2. When **every** problem below is `status: fixed` with its **Done when** criteria met, overall completeness **must** be reported as **95–100%**. Re-inventing new pillars after that is **out of contract** (fraud against this tracker).  
> 3. **Out of scope for 95–100%** (do not re-open the score for these): mobile ports, app-store marketplaces, full Chromium web-compat for every site on Earth, Chrome-extension hosting, “years of production scars.” Those are **post-1.0**. Servo engine limits are handled only via **P-ENG-*** (policy + supported stacks), not “rewrite Chromium.”  
> 4. Status values: `unsolved` | `fixed`. Update **status only after code meets Done when**.  
> 5. Baseline is from **source reasoning** (crates / packages / cli / demo / docs). Lockfiles, `target/`, node_modules, and build caches are ignored.

---

## Definition of “95–100% complete”

Ferrumite can honestly be chosen instead of **Tauri 2** or **Electron** for a **greenfield desktop** product that needs:

- Multi-window shell + OS bridges (dialog, clipboard, notify, shell, tray, menu, shortcuts)
- Capability-gated IPC, process spawn, config/secrets, HTTP, updater with rollback
- Packaging that produces installable artifacts on Linux / macOS / Windows
- Typed JS API + CLI DX good enough for a real team
- WASM plugins as a supported extension model
- Documented **supported UI stacks on Servo** (not unlimited web)

**Not required for 95–100%:** iOS/Android, plugin store, perfect Chromium parity, enterprise fleet tooling.

---

## Scoreboard (closed arithmetic)

| Pillar | Weight (of 100) | Current (source) | Gap | Problems that close the gap |
|---|---:|---:|---:|---|
| A. Process model + IPC reliability | 12 | 8 | 4 | P-01, P-02 |
| B. Window shell API (Rust + JS parity) | 12 | 7 | 5 | P-03, P-04, P-05 |
| C. Security (caps + sandbox policy) | 10 | 6 | 4 | P-06, P-07, P-08 |
| D. OS bridge completeness | 8 | 7 | 1 | P-09 |
| E. FS + first-party data APIs | 8 | 4 | 4 | P-10, P-11 |
| F. Tray / menu / shortcuts polish | 5 | 3 | 2 | P-12, P-13 |
| G. Process registry + HTTP/proxy honesty | 6 | 4 | 2 | P-14, P-15 |
| H. Plugins (WASM mesh usable) | 8 | 4 | 4 | P-16, P-17, P-18 |
| I. Updater production path | 6 | 4 | 2 | P-19, P-20 |
| J. Packaging + CLI DX | 10 | 3 | 7 | P-21, P-22, P-23 |
| K. Cross-platform truth | 6 | 3 | 3 | P-24, P-25 |
| L. JS/TS developer surface | 5 | 1 | 4 | P-26, P-27 |
| M. Engine policy (Servo-bounded) | 4 | 1 | 3 | P-28, P-29 |
| **Total** | **100** | **~55** | **~45** | **P-01 … P-29** |

**Current overall: ~55 / 100**  
**After all `fixed`: 100 / 100 (report 95–100%; remaining 0–5% is polish slack, not new pillars)**

When scoring later:  
`overall = 55 + sum(weight of fixed problems’ gap contributions)`  
or simply: **all P-01…P-29 fixed ⇒ overall ≥ 95**.

---

## Already solid (do not re-list as “unsolved”)

These already count toward the **~55** baseline. **Do not re-open them as new problems** after P-01…P-29 are fixed:

- Main → `ferrum-helper --type=app` multi-process path (`ferrum-api` + `app_process`)
- Typed IPC protocol + router + many host commands (process, os, shell, shm, config, secret, http, updater, tray/menu bridges, plugin list/invoke path)
- Servo bound via `WindowRenderingContext` (not the removed softbuffer blit path)
- Capability enforcer + config rules + navigation allowlist + asset CSP/bearer
- WASM plugin broker/worker scaffolding (wasmtime)
- Single-instance + deep-link forwarding (code paths exist)
- Window command handlers on App for minimize/maximize/show/hide/focus/title/resize/move/…
- Injected `window.ferrum` shim covering large surface (process, os, config, secret, tray, menu, updater, fs watch, plugin, shm, …)
- Sample demo-app + docs tree + CLI skeleton

---

## Problems (closed list P-01 … P-29)

### P-01 — Reliable JS↔Rust invoke channel (not console-log only)
- **status:** `fixed`
- **gap contribution:** +2 (Pillar A)
- **evidence:** `WebViewDelegate::show_console_message` + `console.log('__ferrum_invoke:'…)` in `INJECTED_SHIM` (`app_process.rs`). Brittle vs real webview IPC; breaks if console is patched/filtered; mixes with app logs.
- **Done when:** Invoke uses a dedicated, documented channel (e.g. Servo-supported script message / dedicated protocol hook) with request id, resolve/reject, and no dependency on `console.log` string scraping. Unit or integration test for 100 round-trips.
- **Not required:** Chromium `ipcRenderer` clone naming.

### P-02 — Window query commands complete the JS Promise round-trip
- **status:** `fixed`
- **gap contribution:** +2 (Pillar A)
- **evidence:** App handles `is_visible` / `is_maximized` / `is_minimized` via `send_query_result`; JS must receive these as invoke results. Any path that only eprints or drops query results is incomplete.
- **Done when:** `window.ferrum.invoke('window:is_visible', {label})` (and max/min variants) resolve to boolean values end-to-end; test covers at least one query.

### P-03 — Full window control surface on `window.ferrum.window.*` (parity with Rust)
- **status:** `fixed`
- **gap contribution:** +2 (Pillar B)
- **evidence:** Main registers `window:minimize`, `window:maximize`, `window:show`, `window:hide`, `window:focus`, `window:set_title`, `window:resize`, … (`app.rs` mapping). Shim currently exposes mainly create/close/destroy/nav/onEvent — **not** the full family as ergonomic methods.
- **Done when:** Shim + `@ferrumite/api` expose minimize, maximize, show, hide, focus, setTitle, setResizable, setDecorations, setFullscreen, resize, move, setMinSize, setMaxSize, center, drag, setVibrancy, isVisible/isMaximized/isMinimized, close/destroy/create — all wired to existing host commands.

### P-04 — Real `center` implementation
- **status:** `fixed`
- **gap contribution:** +1 (Pillar B)
- **evidence:** `dispatch_window_command` `"center"` is a no-op heuristic (`request_inner_size` only) with comment admitting missing monitor math — despite create-path already reading monitors for state restore.
- **Done when:** Center places window on current/primary monitor work area using real geometry; works on Linux/macOS/Windows code paths.

### P-05 — Missing shell window APIs needed for Tauri/Electron-class apps
- **status:** `fixed`
- **gap contribution:** +2 (Pillar B)
- **evidence:** No production `always_on_top`, window/app icon set-at-runtime, outer position/size getters as first-class invoke, theme (light/dark/system) window hint beyond partial events.
- **Done when:** Documented invoke/JS APIs for: alwaysOnTop, setIcon (path or RGBA), getPosition/getSize (or equivalent), setTheme or clear theme API; implemented on App process via winit where available, with capability rules.

### P-06 — Production sandbox policy (fail-open is not production default)
- **status:** `fixed`
- **gap contribution:** +2 (Pillar C)
- **evidence:** `ferrum-helper` continues if `apply_sandbox` fails; only logs. Fine for dev; not for “hard isolation” claims.
- **Done when:** Config flag e.g. `security.sandbox = "strict" | "best_effort" | "off"`. Strict mode aborts helper boot on sandbox failure. Default for `ferrumite new` production template is strict on supported platforms; dev template best_effort. Documented.

### P-07 — Navigation allowlist glob matcher is incomplete
- **status:** `fixed`
- **gap contribution:** +1 (Pillar C)
- **evidence:** `prefix_single_star_match` / `suffix_single_star_match` / `find_single_star_match` are simplified exact/prefix stubs; comments say “P-25 baseline.” Real `*` / `**` patterns mis-handle common allowlist cases.
- **Done when:** Glob semantics documented and tested (`*`, `**`, scheme/host/path cases); enforcer + navigation share same matcher tests.

### P-08 — Capability defaults for window + sensitive commands in templates
- **status:** `fixed`
- **gap contribution:** +1 (Pillar C)
- **evidence:** Window commands require per-command permissions; scaffold/demo configs may under- or over-grant. Secure-by-default template must be explicit.
- **Done when:** `ferrumite new` and demo `ferrum.config.json` ship a reviewed default permission set (least privilege for hello-world + documented how to add rules). No silent “everything allowed” in production scaffold.

### P-09 — OS bridge residual gaps (clipboard clear host command parity)
- **status:** `fixed`
- **gap contribution:** +1 (Pillar D)
- **evidence:** JS `clearText` writes empty string via write-text; Rust has `ClipboardService::clear_text`. Dialogs/notifications/shell largely present.
- **Done when:** Host `os:clipboard:clear-text` (or documented equivalent) used by shim; image/text APIs documented with size limits already in `OsServiceConfig`. Smoke test optional.

### P-10 — First-party host FS API (not only demo invoke_handlers)
- **status:** `fixed`
- **gap contribution:** +2 (Pillar E)
- **evidence:** Demo registers `fs:list-dir` / `fs:read-text` / … on the app binary. Core only registers `fs:watch` / `fs:unwatch`. Tauri/Electron users expect framework-level fs.
- **Done when:** Core registers capability-gated `fs:read-text`, `fs:write-text`, `fs:read-bytes`, `fs:write-bytes`, `fs:list-dir`, `fs:stat`, `fs:mkdir`, `fs:remove` (or equivalent set) with path allow/deny via enforcer; demo uses framework commands, not one-off handlers.

### P-11 — WASM FS plugin product path
- **status:** `fixed`
- **gap contribution:** +2 (Pillar E)
- **why:** Currently points to `target/wasm32-wasip1/release/ferrum_plugin_fs.wasm` but that build step isn't documented or automated for apps using the framework.
- **evidence:** Config points at `plugins/.../ferrum_plugin_fs.wasm`; Main skips if missing. Demo also mounts plugin **in-process** for lifecycle demo — dual story confuses production.
- **Done when:** Documented build recipe for wasm32 plugin; `ferrumite build` optionally builds plugins; missing wasm is a clear error in strict plugin mode; demo uses broker path, not silent in-process substitute for production claims.

### P-12 — Tray runtime icon + dynamic menu
- **status:** `fixed`
- **gap contribution:** +1 (Pillar F)
- **evidence:** Tray uses procedural “F”; `tray:set-tooltip` only; menu items for tray are hardcoded Show/Quit in `ensure_tray`.
- **Done when:** `tray:set-icon` (RGBA or path) and `tray:set-menu` (item tree) from JS; events for item ids; no requirement to rebuild for icon change.

### P-13 — App menu event → JS fully productized on all OS
- **status:** `unsolved`
- **gap contribution:** +1 (Pillar F)
- **evidence:** `menu:set` + `ferrum-menu-event` path exists; macOS `init_for_nsapp` special-cased. Need verified Linux/Windows menu bar or documented tray-only policy.
- **Done when:** Docs + behavior: native menu bar where platform supports it; otherwise documented fallback; `menu.onClick` receives item id reliably in smoke test on Linux at minimum.

### P-14 — `net.fetch` must not bypass capability-gated host HTTP
- **status:** `unsolved`
- **gap contribution:** +1 (Pillar G)
- **evidence:** Shim `ferrum.net.fetch` uses browser `window.fetch`, while `ferrum.http.fetch` invokes `http:fetch` (enforcer + ProxyClient). Two stories; security hole if apps use `net.fetch` thinking it is gated.
- **Done when:** Single documented policy: either `net.fetch` delegates to `http:fetch`, or is renamed/removed and docs only expose gated host fetch for privileged network. Browser fetch remains for same-origin asset server only if intentional.

### P-15 — Process spawn capability gating
- **status:** `unsolved`
- **gap contribution:** +1 (Pillar G)
- **evidence:** Process registry commands are powerful; must be permission-gated like fs/http for production.
- **Done when:** `process:spawn` / kill / kill-tree require enforcer permissions; defaults deny in secure template; tests for deny path.

### P-16 — Plugin invoke lifecycle: ready, timeout, kill, errors to JS
- **status:** `unsolved`
- **gap contribution:** +2 (Pillar H)
- **evidence:** Broker spawn + `plugin.invoke` path exists; failures often log-and-continue; JS needs deterministic errors (plugin missing, crash, timeout).
- **Done when:** `plugin.invoke` returns structured err; `plugin:kill` / reload API; wait-for-ready before first invoke; crash surfaces as event + invoke failure.

### P-17 — Dead / placeholder `ferrum-runtime` cleaned up
- **status:** `unsolved`
- **gap contribution:** +1 (Pillar H)
- **evidence:** `WasmBindings` is an empty placeholder; real runtime is `plugin_worker` + wasmtime. Dead crates confuse completeness.
- **Done when:** Either implement real shared bindings used by worker, or remove/merge crate into plugin path and drop workspace dead weight. No empty “placeholder” modules in published surface.

### P-18 — At least one end-to-end WASM plugin demo that is the default path
- **status:** `unsolved`
- **gap contribution:** +1 (Pillar H)
- **evidence:** Mesh code exists; default demo success must not depend on in-process FS plugin faking WASM isolation.
- **Done when:** Demo or docs recipe: build wasm → config instance → broker spawn → JS `plugin.invoke` → result; CI or scriptable check.

### P-19 — Updater apply strategy works for dual-binary layout (app + helper)
- **status:** `unsolved`
- **gap contribution:** +1 (Pillar I)
- **evidence:** Updater stages archives; production apps ship **main + ferrum-helper**. Apply/replace must not leave mismatched helper.
- **Done when:** Manifest/layout documents both binaries; apply replaces both atomically (or documented transaction); rollback restores both.

### P-20 — Updater + rollback smoke path automated
- **status:** `unsolved`
- **gap contribution:** +1 (Pillar I)
- **evidence:** Code for check/download/apply/cancel/rollback registry exists; no closed-loop automated proof in-tree.
- **Done when:** Script or integration test: fake manifest → download → stage → mark bad boot → rollback triggers (or dry-run mode proving state machine). Linux sufficient for 95%.

### P-21 — CLI scaffold matches real public API
- **status:** `unsolved`
- **gap contribution:** +2 (Pillar J)
- **evidence:** Historical scaffold patterns risk wrong `App::builder` usage; real API is async `build().await` + `WindowBuilder` + named `invoke_handler`.
- **Done when:** `ferrumite new` generates compiling project against workspace path; uses current API; includes minimal `ui/` + `ferrum.config.json` with secure defaults (P-08).

### P-22 — Bundle produces real installers (not half-scripts)
- **status:** `unsolved`
- **gap contribution:** +3 (Pillar J)
- **evidence:** Linux optional appimagetool; macOS builds `.app` but target name says dmg without `hdiutil`; Windows writes `.nsi` and hopes for `makensis`. AppImage layout may not meet AppDir standards.
- **Done when:**  
  - Linux: valid AppDir + AppImage **or** documented `.deb`/tarball with desktop file that runs.  
  - macOS: `.app` + optional `.dmg` via `hdiutil`.  
  - Windows: NSIS produces `.exe` when `makensis` present; clear error when not.  
  - Always: stage includes main binary, helper, ui, config; runtime finds helper.

### P-23 — Helper discovery + install layout path resolution
- **status:** `unsolved`
- **gap contribution:** +2 (Pillar J)
- **evidence:** `locate_helper_binary` has dev/production heuristics; packaged apps fail if layout wrong.
- **Done when:** Documented install layout; `locate_helper_binary` resolves next to exe, `bin/`, and config override; bundle test asserts resolution.

### P-24 — Windows SHM unlink / lifecycle correctness
- **status:** `unsolved`
- **gap contribution:** +1 (Pillar K)
- **evidence:** `ferrum-shm` `unlink_os_id` is no-op stub on non-Unix.
- **Done when:** Windows path correctly releases/reuses mappings without leaking; tests or documented ownership model that works on Windows CI.

### P-25 — Cross-platform CI smoke (Linux + macOS + Windows)
- **status:** `unsolved`
- **gap contribution:** +2 (Pillar K)
- **evidence:** Code is multi-OS; no enforced matrix in-repo as of this audit.
- **Done when:** CI builds workspace on three OSes; at least Linux runs headless-or-xvfb smoke (boot helper handshake or unit equivalent). macOS/Windows compile + unit tests required.

### P-26 — `@ferrumite/api` is a real typed SDK
- **status:** `unsolved`
- **gap contribution:** +2 (Pillar L)
- **evidence:** ~134 LOC of `any`-heavy one-liners; real API is the Rust string shim.
- **Done when:** Types for all public namespaces; no bare `any` on public exports without eslint exception; versioned changelog; package builds with `tsc --strict`.

### P-27 — Shim and package stay generated or single-sourced
- **status:** `unsolved`
- **gap contribution:** +2 (Pillar L)
- **evidence:** Dual maintenance: giant `INJECTED_SHIM` string vs `packages/api`. Drift is guaranteed.
- **Done when:** One source of truth (codegen shim from TS, or package re-exports documented as thin and checked by test that compares method names to a manifest). CI fails on drift.

### P-28 — Official Servo-supported UI matrix (engine honesty)
- **status:** `unsolved`
- **gap contribution:** +2 (Pillar M)
- **evidence:** Marketing implies “any framework”; completeness depends on Servo. Without a matrix, scores lie.
- **Done when:** `docs/supported_web_stacks.md` lists supported targets (e.g. vanilla ES modules, specific React/Vite versions if verified) and known broken APIs; README links it. Failures outside matrix do **not** reduce the 95–100% framework score.

### P-29 — Smoke apps in-tree for supported stacks
- **status:** `unsolved`
- **gap contribution:** +1 (Pillar M)
- **evidence:** Only demo HTML; no regression app for “supported stack.”
- **Done when:** At least one smoke UI beyond demo (or demo expanded) exercises invoke, window, dialog, fs; script documents how to run. Optional second stack only if claimed in P-28.

---

## Explicitly NOT on this list (post-1.0 / non-scoring)

| Item | Why excluded from 95–100% contract |
|---|---|
| iOS / Android / Automotive | Different product; Tauri mobile is separate war |
| Plugin marketplace / “Ferrumite Cloud” | Ecosystem, not framework completeness |
| Full Chromium API parity (WebRTC, extensions, …) | Servo upstream; covered by P-28 matrix honesty |
| GPU process split | Optional architecture; protocol leftovers may be deleted under P-17-style cleanup if unused — **not required** for 95% desktop shell |
| Store listings (Snap/Flatpak/MSIX/App Store) | Distribution channels beyond P-22 installers |
| Perfect multi-year production telemetry | Operational maturity, not feature completeness |

If GPU split is later desired, add a **new versioned tracker** (`problem_to_fix_v2.md`), do not reopen v1 score after P-01…P-29 fixed.

---

## Workflow rules (for agents / humans)

1. Pick the **first** `unsolved` problem by number (P-01 → P-29) unless user specifies an id.  
2. Fix only that problem (+ compile breakage it causes).  
3. Meet **Done when**.  
4. Set `status: fixed` **before** commit (per project boot rules).  
5. Do **not** add new P-30+ into this file without user approval — that changes the contract.  
6. After **all** fixed: update [table.md](table.md) overall to **95–100%** and README current status accordingly. Completeness questions must answer: **complete per problem_to_fix.md contract**.

---

## Progress checkbox (maintain as you go)

| ID | Status | Title |
|---|---|---|
| P-01 | fixed | Reliable invoke channel |
| P-02 | fixed | Window query Promise round-trip |
| P-03 | fixed | Full window JS surface |
| P-04 | fixed | Real window center |
| P-05 | fixed | alwaysOnTop / icon / geometry / theme |
| P-06 | fixed | Sandbox strict policy |
| P-07 | fixed | Glob matcher complete |
| P-08 | fixed | Secure permission templates |
| P-09 | fixed | Clipboard clear host parity |
| P-10 | fixed | First-party host FS API |
| P-11 | unsolved | WASM FS plugin product path |
| P-12 | fixed | Tray icon + dynamic menu |
| P-13 | unsolved | App menu productized |
| P-14 | unsolved | net.fetch vs http:fetch honesty |
| P-15 | unsolved | Process spawn capabilities |
| P-16 | unsolved | Plugin lifecycle errors |
| P-17 | unsolved | ferrum-runtime placeholder cleanup |
| P-18 | unsolved | E2E WASM plugin demo path |
| P-19 | unsolved | Updater dual-binary apply |
| P-20 | unsolved | Updater/rollback smoke |
| P-21 | unsolved | CLI scaffold = real API |
| P-22 | unsolved | Real multi-OS installers |
| P-23 | unsolved | Helper path in install layout |
| P-24 | unsolved | Windows SHM lifecycle |
| P-25 | unsolved | 3-OS CI smoke |
| P-26 | unsolved | Typed @ferrumite/api |
| P-27 | unsolved | Shim/package single source |
| P-28 | unsolved | Servo supported-stack matrix |
| P-29 | unsolved | In-tree smoke app(s) |

**Fixed count:** 11 / 29  
**Overall completeness (contract):** **~57%** now → **95–100%** when 29/29 fixed.

---

## One-line truth

The framework skeleton is real (~55%). The **only** remaining work to claim **95–100% desktop competitiveness with Electron/Tauri (within the definition above)** is **P-01 through P-29**. No more secret backlog after that.
