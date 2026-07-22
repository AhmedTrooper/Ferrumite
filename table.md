# Ferrumite completeness vs Electron & Tauri v2

This is based on reading the tree (~**24.5k LOC** Rust in crates + demo/cli, ~**134 LOC** TS facade, 12 docs, branch `four-process`, **v0.1.0**). Verdict is about **when this can actually replace** those frameworks for real shipping apps—not marketing claims in the README.

---

## Bottom line

| Question | Answer |
|---|---|
| **Can it open a window, load HTML, invoke Rust?** | **Yes** — core path is real (`App` → `ferrum-helper --type=app` → winit + Servo). |
| **Can it tackle Electron today?** | **No** for Chromium-class apps. **Maybe** for simple, local, Linux-first tools that tolerate Servo’s web surface. |
| **Can it tackle Tauri v2 today?** | **No** for production DX/ecosystem/packaging. **Closer** on Rust host shape (invoke, caps, multi-window) than on ship readiness. |
| **When does “really tackle” become honest?** | See timeline below. Architecture is ahead of productization. |

---

## Completeness table (code-backed)

Scale: **0–100%** = how far that *capability pillar* is toward matching a **shipping** Electron/Tauri app experience. Not “exists in README.”

| Pillar | LOC / evidence | Completeness | vs Electron | vs Tauri v2 | Notes from source |
|---|---:|:---:|:---:|:---:|---|
| **Process architecture (Main / App / Broker / Worker)** | `ferrum-helper`, `app_process` ~3.5k, `lib.rs` ~3.4k | **75%** | Ahead of concept | Ahead of concept | 4-process model wired; GPU split reserved but **not split** (`renderer`/`gpu` helper types rejected as legacy). Sandbox may soft-fail and continue. |
| **Window lifecycle + multi-window** | `app_process` window cmds, `window_state`, IPC `WindowCreate`/`WindowCommand` | **70%** | Partial | Partial | create/close/destroy, min/max, show/hide, focus, title, decorations, vibrancy, center, nav back/forward/reload, splash close, state persist. Not full BrowserWindow/WebviewWindow API surface. |
| **Renderer (HTML/CSS/JS engine)** | Servo `0.3.0` + webrender | **35–45%** | **Far behind Chromium** | **Behind OS WebViews for real sites** | **This is the hard gate.** You ship Servo, not Chromium/WKWebView. Modern SPAs, media, WebRTC, etc. depend on engine maturity you don’t control. |
| **IPC invoke + events** | `ferrum-ipc-protocol` ~1.3k, router, `INJECTED_SHIM` | **80%** | Competitive shape | Competitive shape | Promise invoke via console bridge, listen/emit, binary events, process/config/notification/updater events. Production-grade protocol design; channel is console-log based (brittle vs real webview IPC). |
| **Capability / security model** | `enforcer` ~480, host config ~500, sandbox ~1k | **65%** | Stronger *design* than default Electron | Competitive with Tauri ideas | Default-deny rules, path perms, navigation allowlist, CSP on asset server, bearer token on assets. Kernel sandbox is **best-effort** (logs and continues on failure). |
| **WASM plugin host** | `plugin_worker` ~600, `plugin_host` ~420, `ferrum-plugin-fs` | **55%** | Novel vs Electron Node | Novel vs Tauri crates | wasmtime path exists; mesh/token work in recent commits. Ecosystem = **one** plugin (`fs`). Not a marketplace. Demo still mounts FS plugin **in-process** in places. |
| **OS bridge (dialogs, clipboard, notify, shell)** | `ferrum-os` ~1.3k + commands in `lib.rs` | **70%** | Partial | Partial | rfd/arboard/notify-rust/shell open paths registered. README still says native dialogs “future” in one table—**code is ahead of that cell**. |
| **FS + watch** | plugin + `fs:watch`/`unwatch` | **60%** | Partial | Partial | list/read/write/stat + notify watch. Not a full Node `fs` / Tauri `fs` plugin set (no recursive tree APIs, permissions UX, etc.). |
| **Tray / menu / global shortcuts** | tray/menu bridge cmds, `muda`, `global-hotkey` | **55%** | Thin | Thin | init/tooltip/menu set; runtime tray icon still partial per README. |
| **Process registry (spawn/kill/streams)** | `ferrum-process-registry` ~1.4k | **75%** | Competitive subset | Competitive subset | spawn/list/kill/tree, stdout/stderr chunk events, helper restart. Not full `child_process` parity. |
| **HTTP / proxy** | `ferrum-net` ~1k, `http:fetch` | **65%** | Partial | Partial | Proxy scopes + PAC/no_proxy + gated fetch. Not full `net`/`session`/cookie jar like Electron. |
| **Config + secrets** | `ferrum-config` ~560 | **70%** | Good | Good | scoped store + secret store + live change events. |
| **Single-instance + deep links** | `ferrum-single-instance` ~1k | **70%** | Partial | Partial | Unix + Windows impls, cold/warm deep links forwarded to JS. |
| **Auto-updater + rollback** | `ferrum-updater` ~1.5k | **65%** | Interesting (rollback) | Competitive idea | Signed manifest, stage, apply, cancel, progress events, `RollbackRegistry`. Not battle-tested installers/codesign pipelines. |
| **Embedded asset server** | `asset_server` ~411 | **75%** | Good enough | Good enough | axum + CSP + bearer gate. Local dist only (remote URL = future). |
| **JS/TS developer package** | `packages/api` **~134 LOC** | **25%** | Far behind | Far behind | Thin `window.ferrum.*` wrappers, almost no types. Real API is the injected shim string in `app_process.rs`. |
| **CLI / scaffolding / bundle** | `cli` ~842 | **40%** | Far behind `electron-forge`/`builder` | Far behind `tauri-cli` | `new`/`build`/`dev`/`bundle`. Bundle = tar.gz + optional appimagetool/makensis/codesign—**scaffolding, not a mature ship pipeline**. |
| **Cross-platform production proof** | cfg branches in sandbox/process/single-instance | **45%** | Untested vs Electron’s scale | Untested vs Tauri’s scale | Code is written for Linux/macOS/Windows. Sandbox/shm have platform stubs/no-ops. No evidence of CI matrix shipping signed artifacts for all three. |
| **Packaging / stores** | README future + CLI | **20%** | Far behind | Far behind | App Store / Play / MSIX / snap / flatpak explicitly future. |
| **Mobile** | README only | **0%** | N/A (Electron weak too) | Far behind Tauri | Stated future. |
| **Ecosystem / plugins marketplace** | 1 plugin crate | **5%** | Far behind | Far behind | No npm of plugins, no community. |
| **Test / verification depth** | ~unit tests scattered; empty `problem_to_fix.md` | **35%** | Far behind | Behind | Unit tests exist in many crates; almost no E2E “real app suite.” Root `test_*.rs` are tiny stubs. |
| **Docs** | 12 guides + large README | **55%** | Partial | Partial | Architecture/docs ambitious; some README claims overstate (perf numbers, dialog “future” vs code). |

### Weighted overall (honest)

| Target competitor | “Can we *compete as a product category*” | “Can we *replace them for a real app today*” |
|---|---:|---:|
| **Electron** | **~40%** | **~15–25%** (only simple apps, if Servo OK) |
| **Tauri v2** | **~45%** | **~20–30%** (Rust-shaped host is closer; DX/packaging/web engine lag) |

---

## What is already “real” (not vapor)

These are substantial, not empty folders:

1. **App process model** — Main daemon + `ferrum-helper --type=app` owns winit/Servo (`app.rs`, `app_process.rs`).
2. **IPC surface** — Large `MessageType` enum (invoke, window, process, proxy, config, OS, shm, deep link, updater, plugins…).
3. **Registered host commands** — process, proxy, config/secret, fs watch, OS dialogs/clipboard/notifications, shell, shm, updater, tray/menu/shortcut, http:fetch, splash, plugins.
4. **Security direction** — enforcer + navigation allowlist + asset bearer + optional OS sandbox profiles.
5. **Updater with rollback** — unusual and present in code.
6. **Injected `window.ferrum` shim** — the actual JS API (hundreds of lines in `app_process.rs`), not the tiny TS package.

---

## What still blocks “really tackle”

### 1. Servo web compatibility (biggest)

Electron wins because **Chromium runs the web**. Tauri wins because **system WebViews run most of the web**. Ferrumite’s product bet is Servo. Until Servo reliably runs React/Vue/Svelte SPAs, media, WebRTC, storage, fonts, etc., you cannot honestly claim Electron/Tauri replacement for mainstream apps.

### 2. Ship pipeline

CLI `bundle` is a start (stage dir + tar + optional external tools). Missing: reliable multi-OS installers, notarization, update channels in the wild, crash reporting, code signing defaults, CI release matrix.

### 3. DX package

`@ferrumite/api` is a typed façade over globals (~3–24 lines per module). Tauri/Electron win on polish, types, examples, plugins.

### 4. Cross-platform truth

Architecture is cross-platform in source. Production truth is “does it run signed on Win/mac/Linux every release?” That is not demonstrated by volume of Linux-focused work alone.

### 5. Ecosystem

One FS plugin vs Electron’s Node world vs Tauri’s `tauri-plugin-*` set.

### 6. Hardening

Sandbox soft-fail, console-based invoke, empty problem tracker, limited E2E—fine for framework build phase, not for “drop Electron” claims.

---

## When will it *really* be able to tackle them?

Not calendar magic—**gates**. Treat these as milestones:

| Milestone | Meaning | Rough readiness |
|---|---|---|
| **M0 — Lab** *(now)* | Hello window, invoke, tray/demo on a dev machine | **You are here** for architecture demos |
| **M1 — Internal tools** | Simple internal admin/kiosk apps on **one** OS, no heavy web APIs | **Near / partial now** if Servo handles that UI |
| **M2 — Tauri-class simple desktop** | Multi-window, dialogs, fs, updater, single-instance, signed packages on **3 OSes**, stable CLI | **~6–12 months** of productization *if* Servo keeps pace for *your* UI stack |
| **M3 — Electron-class web apps** | Same as M2 **plus** Chromium-level web compat (or a clear subset policy: “we only support apps that pass Servo compat suite”) | **12–24+ months**, dominated by **Servo**, not your Rust glue |
| **M4 — Category replacement** | Plugin marketplace, mobile optional, enterprise packaging, years of production scars | **Multi-year** |

### Direct answers

- **Tackle Tauri v2 (same niche: Rust host + web UI, small teams):**  
  **Possibly first**, because the host shape already mirrors Tauri (invoke, caps, config, multi-window, shell/fs).  
  **Blockers:** packaging/DX/ecosystem + **whether Servo is good enough for those UIs**.  
  **Realistic “serious alternative for greenfield simple apps”:** after **M2** (~**6–12 months** of focused ship work), not because more crates appear.

- **Tackle Electron (Chromium apps, JS-first teams, huge web surface):**  
  **Much later.** The multi-process + WASM story is interesting; it does **not** replace Chromium.  
  **Realistic “can displace Electron for a non-trivial product”:** only after **M3**, and only for apps that **accept Servo** or the renderer strategy changes. That is **not** “next quarter of framework glue.”

---

## Architecture vs product (important distinction)

| Layer | State |
|---|---|
| **Framework skeleton** (processes, IPC, enforcer, helper, updater design) | **Surprisingly advanced for 0.1.0** — ~10k LOC in `ferrum-core` alone |
| **Product surface** (TS API, CLI, installers, plugins, multi-OS CI, docs accuracy) | **Early** |
| **Engine bet** (Servo as Chromium/WebView replacement) | **Exists, not proven for category war** |

So: **you can tackle Electron/Tauri *as an architecture competitor* in design discussions today**; **you cannot tackle them as default production choices for most apps yet**.

---

## Practical “what class of app works when”

| App class | When Ferrumite can honestly be chosen |
|---|---|
| Demo / research / internal prototype | **Now** (with eyes open) |
| Simple local tool (forms, settings, light DOM) on Linux | **Near-term** if you validate Servo on that UI |
| Discord/Slack/Figma-class (WebRTC, media, complex web) | **Not until Servo (or engine strategy) catches up** — framework code is not the bottleneck |
| Plugin marketplace product (Obsidian-like) | Architecture points the right way; **product/ecosystem still early** |
| Mobile | **Not on roadmap in code** |

---

## Summary table (one glance)

| Dimension | Score | When “real” |
|---|:---:|---|
| Core host + IPC + multi-process | **High** | Now (framework) |
| OS / window / process / updater building blocks | **Medium–high** | M1–M2 |
| JS DX + packaging + ecosystem | **Low** | M2 |
| Web engine parity with Electron | **Low** | M3 / Servo-dependent |
| Web engine comfort vs Tauri (OS webview) | **Low–medium** | M2 only if UI is Servo-safe |
| Overall vs **shipping Electron** | **~20%** | **12–24+ months** for non-trivial web apps |
| Overall vs **shipping Tauri v2** | **~25–30%** | **6–12 months** for simple greenfield desktop if packaging + Servo hold |

---

## One-liner

The repo is a **serious multi-process Rust desktop *framework skeleton*** with real invoke/OS/updater work; it is **not yet** a production Electron/Tauri replacement. It will “really tackle” Tauri-class simple apps first (after packaging + multi-OS ship + Servo validation), and Electron-class apps only if Servo (or a different renderer strategy) closes the web-compat gap—not because more host crates land.

---

*Generated from a line-by-line source review of the Ferrumite workspace (branch `four-process`, v0.1.0).*
