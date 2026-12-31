<div align="center">

# Ferrumite

**A cross-platform desktop framework with a shipped renderer (Servo + webrender), multi-process isolation, and sandboxed WASM plugins — Rust host, HTML/CSS/JS UI.**

[![License: MIT OR Apache-2.0](https://img.shields.io/badge/License-MIT%20OR%20Apache--2.0-blue.svg)](LICENSE-MIT)
[![Rust 2024](https://img.shields.io/badge/rust-2024-orange.svg)](https://doc.rust-lang.org/edition-guide/rust-2024/)
[![Status](https://img.shields.io/badge/status-0.2.0%20productizing-informational.svg)](#current-status)
[![Platforms](https://img.shields.io/badge/platforms-Linux%20%7C%20macOS%20%7C%20Windows-success)](#cross-platform)
[![Renderer](https://img.shields.io/badge/renderer-Servo%20%2B%20webrender-9b6a4d)](#architecture)

**Ferrumite is a Rust-first desktop framework that ships its own HTML/CSS/JS engine and runs third-party plugin code in fuel-bounded WASM workers under OS sandbox profiles.** The host architecture, security layer, and CI contract gates are further along than multi-OS installer automation and web-engine parity with Chromium/Electron.

[Quick Start](#quick-start) · [Current status](#current-status) · [Architecture](#architecture) · [vs Tauri / Electron](#ferrumite-vs-tauri-2x-vs-electron) · [Roadmap](#roadmap) · [Contributing](#contributing)

</div>

---

## Table of Contents

1. [What is Ferrumite?](#what-is-ferrumite)
2. [Why does it exist?](#why-does-it-exist)
3. [Current status](#current-status)
4. [Quick Start](#quick-start)
5. [Architecture](#architecture)
6. [JavaScript surface](#javascript-surface)
7. [Isolation & Security](#isolation--security)
8. [Ferrumite vs. Tauri 2.x vs. Electron](#ferrumite-vs-tauri-2x-vs-electron)
9. [Cross-platform](#cross-platform)
10. [Features](#features)
11. [Performance & footprint](#performance--footprint)
12. [Project layout](#project-layout)
13. [Documentation](#documentation)
14. [Roadmap](#roadmap)
15. [Contributing](#contributing)
16. [License](#license)

---

## What is Ferrumite?

Ferrumite is an opinionated, Rust-native framework for building cross-platform desktop applications. It pairs a trusted Rust **Main daemon** with a GPU-backed **App renderer** (Servo + webrender) and an on-demand **WASM plugin mesh** (wasmtime). The renderer is **shipped with the app**, so rendering does not depend on each Linux distro's WebKitGTK version.

It is designed for: **Rust backend + HTML/CSS/JS frontend**, with a hard wall between untrusted plugin code and the host.

It is **not** Electron and **not** Tauri. The three frameworks look similar at a glance but occupy different parts of the design space (see [comparison](#ferrumite-vs-tauri-2x-vs-electron)).

**Maturity note:** workspace version is **0.1.0** with a stabilized **v0.2 Rust public API allowlist** ([docs/public_api.md](docs/public_api.md)). Core runtime, multi-process isolation, capability enforcement, strict-by-default sandboxing with runtime attestation, signed auto-updates, first-party WASM plugins, and CI drift/lint gates are real and code-backed; multi-OS signed installer CI proof and Servo web-compat breadth remain active work. See [docs/security_model.md](docs/security_model.md), [docs/sandbox_privileges.md](docs/sandbox_privileges.md), and [docs/supported_web_stacks.md](docs/supported_web_stacks.md) for current boundaries.

---

## Why does it exist?

Three problems the existing frameworks do not solve together:

1. **Linux renderer consistency.** WebKitGTK versions vary across distros. An app built on system WebViews can look different on the user's machine than on the dev box. **Ferrumite ships Servo + webrender**, trading size for an identical engine version everywhere (Electron's idea, Rust engine).

2. **Third-party plugin isolation.** Extension marketplaces need untrusted code. Node modules in Electron often share too much privilege; Rust crates in Tauri compile into the host with no WASM sandbox. **Ferrumite's plugin model is WASM-first** (`wasmtime`), fuel-bounded, with per-plugin OS sandbox profiles and per-worker default-deny capability manifests.

3. **Rust-shaped host, JS-shaped UI.** Backend and OS bridge stay in Rust; UI stays web. Production UI assets load directly through Servo's native **`ferrum://` custom protocol** (no open localhost port), while local dev servers (e.g. Vite HMR) seamlessly switch to the embedded `axum` HTTP proxy path.

---

## Current status

| Area | Reality (code) |
|---|---|
| **Hello window + invoke** | Working path: Main → `ferrum-helper --type=app` → `winit` + Servo (`WindowRenderingContext`) + injected `window.ferrum` over locked `POST http://ferrum.invoke/?payload=...` |
| **Process model** | **Main daemon + App (Renderer + GPU)** always; on-demand **PluginBroker + per-plugin PluginWorker** when plugins are configured. Legacy `--type=renderer` / `--type=gpu` are rejected (protocol variants remain reserved) |
| **Asset serving** | Production defaults to native **`ferrum://`** protocol (canonicalized root, path-traversal guarded, zero localhost ports; does not inject an HTTP CSP header yet); `"asset_protocol": "http"` or `build.dev_server` uses embedded `axum` HTTP with CSP middleware |
| **OS APIs** | Dialogs (`rfd`), clipboard text + bounded RGBA images (`arboard`), notifications (`notify-rust`), tray (including PNG/RGBA `tray:set-icon`), native menus, shell open — **implemented** in `ferrum-os` + `ferrum-core` |
| **Security** | Default-deny capability enforcer + per-window/origin caller bindings + SSRF-guarded `http:fetch` + navigation allowlist. Kernel sandbox is **`strict` by default** (aborts boot on failure) with `--type=app` runtime `SandboxAttestation`; Linux `unshare` requires `CAP_SYS_ADMIN` today (set `"sandbox": "best_effort"` for unprivileged Linux dev/CI; `FERRUMITE_SKIP_SANDBOX=1` is dev-only and ignored in release builds unless built with `--features allow-skip-sandbox`); Windows uses `JobObject` + integrity levels (not AppContainer); macOS SBPL backend currently has compile/profile defects |
| **JS package & contract** | `@ferrumite/api` (`packages/api`) exposes typed TypeScript modules across all bridge namespaces plus `packages/api/shim.js`; `@ferrumite/api` ↔ `shim.js` parity is verified by `test_drift.js` and bridge sealing by `test_shim_isolation.js`, while `ferrum-bridge-contract` performs static source/regex channel discovery (`test_ui_smoke.js` currently enumerates 0 channels in its VM stub — see [Known gaps](#partial--known-gaps)) |
| **Plugins** | 3 first-party WASM plugins in tree (`ferrum-plugin-fs`, `ferrum-plugin-sqlite`, `ferrum-plugin-kv`) + npm plugin auto-discovery on `ferrumite-cli build` |
| **CLI / bundle** | `ferrumite-cli` supports `new`, `build`, `dev`, `bundle` (Linux AppImage/Snap/Flatpak/tar.gz, macOS DMG/codesign/notarize/App Sandbox, Windows NSIS/MSIX/signtool), `generate-key`, `sign-update`. Linux AppImage is a verified CI golden path; macOS/Windows signed installer CI proof is still pending |
| **vs shipping Electron** | Not a drop-in replacement for Chromium-class apps (Servo web-compat is the gate) |
| **vs shipping Tauri 2** | Closer on Rust host shape and capability model; behind on ecosystem size, mobile, and cross-OS installer maturity |

**Honest one-liner:** multi-process runtime, GPU-backed Servo rendering, strict-by-default sandboxing with attestation, capability enforcer, signed updater with rollback, first-party WASM plugins, and CI drift/lint gates are real and code-backed; multi-OS signed installer automation and broader web-engine parity are the remaining productization work.

---

## Quick Start

> **Prerequisite**: Rust 1.85+ (2024 edition), `cargo`. On Linux: `libgtk-3-dev`, `libxcb-shape0-dev`, `libxcb-xfixes0-dev`, `libssl-dev` (and typical build tools).

### Run the examples

```bash
git clone <this-repo>
cd ferrumite
cargo build --release -p ferrum-api -p ferrum-helper

# Minimal single-window IPC smoke app (or run ./run_smoke.sh)
cargo run --release -p minimal

# Multi-window + capability-gated invoke demo
cargo run --release -p capability-demo
```

Main spawns `ferrum-helper --type=app`, which owns the OS window and GPU-backed Servo instance. Local UI assets are loaded directly via `ferrum://` (or the embedded asset server in dev/HTTP mode).

### Minimal app shape

The public builder is async `build()` then sync `run()` (see `examples/minimal/`):

```rust
// src/main.rs
use ferrum_api::app::App;
use ferrum_api::window::WindowBuilder;
use ferrum_core::command;

#[command]
fn greet(name: String) -> Result<String, String> {
    Ok(format!("Hello, {name}!"))
}

#[tokio::main]
async fn main() -> ferrum_api::error::Result<()> {
    let window = WindowBuilder::new()
        .title("My App")
        .inner_size(1024.0, 768.0)
        .resizable(true);

    let app = App::builder()
        .with_window(window)
        .html_path("ui/index.html")
        .invoke_handler("greet", greet)
        .build()
        .await?;

    app.run()
}
```

```html
<!-- ui/index.html -->
<script>
  window.ferrum.invoke("greet", { name: "world" })
    .then((r) => console.log(r));
</script>
```

Optional CLI scaffolder (from `cli/`, package `ferrumite-cli`):

```bash
cargo run -p ferrumite-cli -- new myapp
```

---

## Architecture

```
┌──────────────────────────────────────────────────────────────────────┐
│                        Ferrumite application                         │
│                                                                      │
│  ┌──────────────┐   POST http://ferrum.invoke    ┌────────────────┐  │
│  │   Frontend   │ ─────────────────────────────► │  Rust backend  │  │
│  │ HTML/CSS/JS  │ ◄───────────────────────────── │ (Main daemon)  │  │
│  │  (Servo +    │   IPC events / SHM bulk data   │ - #[command]   │  │
│  │   webrender) │                                │ - enforcer     │  │
│  └──────────────┘                                │ - OS, updater, │  │
│         ▲                                        │   config, net  │  │
│         │ direct GPU surface                     └───────┬────────┘  │
│         │ (WindowRenderingContext)                       │           │
│         │                               ┌────────────────┼─────────┐ │
│         ▼                               ▼                          ▼ │
│  ┌──────────────────────┐   ┌───────────────────────┐   ┌──────────┐ │
│  │ App process          │   │ PluginBroker          │   │ Plugin   │ │
│  │ (--type=app)         │   │ (--type=plugin-broker)│   │ Worker   │ │
│  │ winit + Servo + GPU  │   │ on-demand supervisor  ├──►│ (per     │ │
│  │ ferrum:// protocol   │   │                       │   │  .wasm)  │ │
│  │ SBPL/Job/seccomp*    │   │ SBPL/Job/seccomp*     │   │ wasmtime │ │
│  └──────────────────────┘   └───────────────────────┘   │ + fuel*  │ │
│                                                         └──────────┘ │
└──────────────────────────────────────────────────────────────────────┘
* Kernel sandboxing is `strict` by default (helper aborts boot on apply
  failure), with `--type=app` reporting runtime `SandboxAttestation` to Main;
  Linux `unshare` requires `CAP_SYS_ADMIN` today, so set `"sandbox": "best_effort"`
  in `ferrum.config.json` for unprivileged dev/CI. See `docs/sandbox_privileges.md`.
```

### Processes in use today

| Process | Binary / role | Sandbox profile |
|---|---|---|
| **Main** | Your app binary (`ferrum-api` + `ferrum-core`) | Trusted daemon (no sandbox) |
| **App** | `ferrum-helper --type=app` | Renderer-grade (`WindowRenderingContext` direct GPU compositing) |
| **PluginBroker** | `ferrum-helper --type=plugin-broker` *(spawned on demand when plugins are configured)* | PluginBroker |
| **PluginWorker** | `ferrum-helper --type=plugin-worker` *(one per WASM plugin)* | PluginWorker (strictest) |

**Direct GPU rendering in App (why there is no separate GPU process):** Servo's `WindowRenderingContext` + `webrender` composites directly onto each `winit` window's GPU surface inside `--type=app`, replacing the removed legacy offscreen software-render + SHM + `softbuffer` blit pipeline. Legacy `--type=renderer` and `--type=gpu` flags are rejected at helper startup, while dedicated GPU message variants remain reserved in `ferrum-ipc-protocol` if an optional split is added later.

**IPC & shared memory:** Inter-process communication uses typed `MessageHeader` + JSON control packets (and bincode between broker and workers) over `ipc-channel`, routed by process identity. `ferrum-shm` / `ferrum-shm-bridge` create real OS shared-memory segments across Rust processes by handle ID; the JS-facing `shm:read` / `shm:write` invoke commands currently encode payloads as base64 over JSON rather than mapping directly into JS `ArrayBuffer` memory.

**JS → Rust invoke transport:** `window.ferrum.invoke(cmd, args)` uses a locked **`POST http://ferrum.invoke/?payload=<encoded-json>`** transport intercepted in Servo's resource loader (method-validated, 64 KiB decoded payload cap, max 256 concurrent calls, 30s timeout; bulk data uses `shm:*`). Structured errors use `InvokeError { code, message }` (with framework codes `4000` invalid payload, `4001` permission denied, `4004` not found).

---

## JavaScript surface

**Backend is Rust-first; most app UI code can still be JS.** The runtime API is `window.ferrum.*`, backed by `packages/api/shim.js` and typed TypeScript modules in `@ferrumite/api` (`packages/api/src/`): `app`, `config`, `core`, `errors`, `fonts`, `fs`, `http`, `menu`, `net`, `os`, `plugin`, `process`, `secret`, `security`, `shell`, `shm`, `shortcut`, `splashscreen`, `tray`, `updater`, and `window`.

```javascript
// Invoke a Rust handler
await window.ferrum.invoke("greet", { name: "world" });

// Windows
await window.ferrum.window.create({ label: "settings", /* ... */ });
window.ferrum.window.onEvent("drag-drop", (e) => { /* ... */ });

// OS bridge
await window.ferrum.os.dialog.openFile({ /* ... */ });
await window.ferrum.os.clipboard.readText();
await window.ferrum.os.notification.send({ title: "Hi", body: "..." });
await window.ferrum.shell.openUrl("https://example.com");

// HTTP (capability-gated & SSRF-protected host fetch)
await window.ferrum.http.fetch("https://api.example.com", { method: "GET" });
```

Bridge consistency is checked in CI: `packages/api/test_drift.js` verifies `@ferrumite/api` ↔ `packages/api/shim.js` parity across all namespaces, `packages/test/test_shim_isolation.js` verifies V8 sealing of `window.ferrum`, and `ferrum-bridge-contract` statically discovers Rust invoke channels from source (note: `packages/test/test_ui_smoke.js` currently enumerates 0 channels in its stub VM due to missing globals — see [Known gaps](#partial--known-gaps)).

### The split, concretely

| You write this in JS | You write this in Rust |
|---|---|
| UI (React/Vue/Svelte/vanilla — **if Servo supports your stack**) | `#[command]` / `invoke_handler` / `gated_invoke_handler` handlers |
| DOM, layout, app state | Capability rules & caller bindings in `ferrum.config.json` |
| `window.ferrum.*` / `@ferrumite/api` calls | Updater keys, sandbox policy, plugin broker config |
| Events, drag-drop handlers | Anything that must touch the OS beyond the built-in bridge |

**Caveat:** "any web framework" depends on **Servo web compatibility**, not only Ferrumite glue. Validate your UI stack on Servo before committing a product. See the [Supported Web Stacks](docs/supported_web_stacks.md) matrix.

---

## Isolation & Security

Threat model for plugins: **worst-case untrusted `.wasm`**. Host code and config trust Main. See [docs/security_model.md](docs/security_model.md) and [docs/sandbox_privileges.md](docs/sandbox_privileges.md) for the full breakdown.

### Layers

1. **Process isolation** — Each `PluginWorker` runs in a dedicated OS process supervised by `PluginBroker`; `App` runs separately from Main with bounded crash recovery and watchdog supervision.
2. **WASM engine + fuel isolation** — Each plugin worker instantiates its own `wasmtime::Engine` with fuel metering enabled to trap runaway guests, plus an isolated preopened data directory.
3. **Default-deny capability gating** — `CentralizedCapabilityEnforcer` validates identifiers against the framework catalogue ([docs/permissions.md](docs/permissions.md)), enforces path/URL wildcard allow/deny rules (deny overrides allow, denied paths/URLs redacted in logs), supports per-window/per-origin `bindings`, and loads isolated per-plugin manifests inside each plugin worker.
4. **Strict-by-default OS sandboxing + runtime attestation** — `ferrum-helper` applies OS sandbox profiles **before** entering its role loop, defaulting to **`strict`** (aborts boot on failure; set `"sandbox": "best_effort"` or `"off"` for unprivileged dev/CI; `FERRUMITE_SKIP_SANDBOX=1` is dev-only and ignored in release builds unless compiled with `--features allow-skip-sandbox`). Current platform implementation status:
   - **Linux**: `unshare(CLONE_NEWPID | CLONE_NEWNET [+ CLONE_NEWNS for plugin workers])` + `seccompiler` BPF allowlist. `CLONE_NEWUSER` is not used, so `CAP_SYS_ADMIN` is required today (unprivileged Linux runs hit `EPERM` before seccomp installs).
   - **Windows**: `JobObject` (`UIRestrictions`) + Mandatory Integrity Control (`Medium`/`Low` integrity via `SetTokenInformation`) — **not** AppContainer; `ProcessMemoryLimit` currently leaves `LimitFlags` unset.
   - **macOS**: SBPL profile definitions exist in `crates/ferrum-sandbox/src/macos.rs`, but macOS enforcement is currently incomplete/broken (`lib.rs` calls `enforce_macos_sandbox` instead of `apply_macos_sandbox`, `(deny default)` is commented out in the SBPL header, and self-re-exec lacks `CommandExt` and a loop guard).
   - **Attestation**: `--type=app` sends a `SandboxAttestation` IPC report to Main (`core.kernel_isolation_active()`); `plugin-broker` and `plugin-worker` do not yet report attestation packets.
5. **Native `ferrum://` assets, navigation allowlist, CSP & SSRF guard** — Production loads UI assets over `ferrum://` with canonicalized path-traversal checks and no open localhost port (note: HTTP `Content-Security-Policy` headers are currently injected in localhost HTTP mode via `asset_server.rs`, not yet on `ferrum://` responses). Dangerous schemes (`javascript:`, `data:`, `vbscript:`, `file:`) are unconditionally blocked; external navigation and IPC origins require allowlist globs. Host `http:fetch` blocks non-HTTP(S) schemes, private/loopback/link-local/cloud-metadata IPs and `localhost`, and disables automatic redirects (DNS rebinding remains a documented future hardening item).

### Per-profile sandbox summary

| Profile | Linux (`CAP_SYS_ADMIN` today) | macOS *(incomplete/broken today)* | Windows (`JobObject` + MIC) |
|---|---|---|---|
| **Renderer / App** | namespaces + seccomp allowlist | SBPL scheme drafted in `macos.rs` | Job Object + Medium integrity |
| **Gpu** *(reserved)* | broader GPU/EGL-oriented profile | Metal/IOKit scheme drafted | Job Object (no UIRestrictions) |
| **PluginBroker** | + clone/exec/wait for workers | process-exec scheme drafted | Medium integrity + UIRestrictions |
| **PluginWorker** | tightest (no network/exec) | deny network/exec scheme drafted | **Low** integrity + UIRestrictions |

---

## Ferrumite vs. Tauri 2.x vs. Electron

### Design space (not a maturity claim)

| | **Ferrumite (0.1)** | **Tauri 2.x** | **Electron** |
|---|---|---|---|
| Backend | Rust | Rust | JavaScript / TypeScript |
| Renderer | **Servo + webrender (shipped)** | OS WebView | Chromium (shipped) |
| Plugin model | **WASM (sandboxed) + per-plugin enforcer** | Rust crates / plugins | Node / utility processes |
| Processes (typical) | **Main + App (Renderer+GPU)** (+ on-demand Broker/Workers) | Host + WebView | Main + renderer (+ gpu/utility) |
| JS UI support | Via Servo (subset of the full web) | Mature OS WebViews | Full Chromium web |
| Mobile | Future | First-class | Limited / third-party |
| Bundle size (empty, order of magnitude) | Tens of MB (shipped engine) | Few MB | ~100 MB class |
| Linux rendering consistency | Same engine binary everywhere | WebKitGTK-dependent | Same Chromium everywhere |
| Auto-updater | Ed25519-signed manifests + **`RollbackRegistry`** | Mature ecosystem tooling | Mature ecosystem tooling |
| Default-deny capabilities | Yes (host + per-plugin enforcers) | Yes | Opt-in / app-dependent |
| Ecosystem / plugins | **3 first-party WASM plugins (`fs`, `sqlite`, `kv`)** | Large | Huge |
| Production readiness | **Early / productizing** | Production | Production |

### When to pick each (honest)

| **Pick Ferrumite if…** | **Pick Tauri 2.x if…** | **Pick Electron if…** |
|---|---|---|
| You want a **shipped Rust renderer** and multi-process host design and accept early tooling | You need **mature DX, mobile, plugins, installers today** | Team is **JS-only** or needs **full Chromium** APIs |
| You are building **extension isolation** around WASM and can invest in the framework | Bundle size and OS WebView are acceptable | Porting an existing Electron app |
| You are prototyping / internal tools on a **Servo-safe** UI | You want the best small-team ship path now | You need Chrome-level web compatibility |

---

## Cross-platform

Code targets **Linux, macOS, and Windows** and `.github/workflows/ci.yml` defines a three-OS matrix, though practical maturity differs by platform today: Linux is the primary verified target (including the AppImage golden-path CI job), Windows compiles with Job Object + MIC sandboxing (memory-limit flag not yet activated), and macOS currently has a compile/profile gap in `crates/ferrum-sandbox/src/macos.rs` (`enforce_macos_sandbox` vs `apply_macos_sandbox`).

| | **Linux** | **macOS** | **Windows** |
|---|---|---|---|
| Renderer | Servo + webrender (`WindowRenderingContext`) | Servo + webrender (`WindowRenderingContext`) | Servo + webrender (`WindowRenderingContext`) |
| Sandbox | `unshare` + seccomp (strict default, requires `CAP_SYS_ADMIN` today; `best_effort` opt-in) | SBPL drafted in `macos.rs` *(currently broken/unverified)* | Job Object + Medium/Low integrity (strict default; `best_effort` opt-in; memory limit flag unset) |
| Windowing | `winit` | `winit` | `winit` |
| Asset transport | `ferrum://` default (`axum` HTTP for dev/opt-in) | `ferrum://` default (`axum` HTTP for dev/opt-in) | `ferrum://` default (`axum` HTTP for dev/opt-in) |
| Native dialogs | `rfd` | `rfd` | `rfd` |
| Clipboard | `arboard` | `arboard` | `arboard` |
| Notifications | `notify-rust` | `notify-rust` | `notify-rust` |
| Auto-update | `ferrum-updater` + `RollbackRegistry` | same | same |
| IPC | `ipc-channel` | `ipc-channel` | `ipc-channel` |
| Single-instance / deep links | Unix `flock` impl | Unix `flock` impl | Windows named Mutex impl |

Rendering is **the same engine version** on every machine because Servo ships with the app (same trade-off class as Electron shipping Chromium; see [docs/supply_chain.md](docs/supply_chain.md) for the CVE/pin policy).

---

## Features

### Implemented in tree (0.1 / v0.2 API)

- **Multi-process GPU-backed App helper**: `winit` 0.30 + Servo `WindowRenderingContext` direct compositing, watchdog ping/pong, bounded crash recovery, and runtime window restoration
- **Window management**: multi-window create/close/destroy, min/max, show/hide, focus, title, decorations, center, vibrancy, navigation (`go-back`/`go-forward`/`reload`), atomic geometry state persistence
- **Application lifecycle**: splashscreen close invoke + JS shim, typed `before-exit` lifecycle events, capability-gated `app:relaunch`, graceful shutdown
- **Native desktop shell**: system tray (`tray:init`, `tray:set-tooltip`, `tray:set-menu`, PNG path & raw RGBA `tray:set-icon`), native application menus (`muda`), global shortcuts (`global-hotkey`) + in-window shortcut manager
- **Security & capabilities**: default-deny `CentralizedCapabilityEnforcer`, Tauri-shaped permission catalogue, per-window/origin caller bindings, `gated_invoke_handler`, `#[command]` macro (`Option<T>`), structured `InvokeError { code, message }`, strict-by-default kernel sandboxes (Linux namespaces+seccomp, Windows JobObject+MIC; macOS SBPL incomplete) with `--type=app` `SandboxAttestation`
- **Asset & network layer**: native `ferrum://` custom protocol (default, traversal-guarded, zero open ports), embedded `axum` asset server/dev proxy (with HTTP CSP middleware), SSRF-protected `http:fetch` via `ferrum-net` (scoped proxy registry, PAC, `no_proxy`, redirects disabled)
- **Filesystem & OS bridges**: native file watchers (`fs:watch`/`fs:unwatch`), capability-gated `fs:*` operations, custom font loading (`font:load`), native dialogs, bounded RGBA/text clipboard, notifications with action events, shell openers (`open-url`, `open-path`, `show-in-folder`)
- **Process supervision & IPC**: `ferrum-process-registry` (spawn, list, kill, OS-level kill-tree, stdout/stderr chunk events), Rust/IPC shared-memory segment registry (`ferrum-shm` / `ferrum-shm-bridge`, exposed to JS via base64 `shm:*` commands), single-instance locking + cold/warm deep-link forwarding
- **Config, secrets & auto-updater**: live-reloading `ConfigStore` + OS-keyring `SecretStore` (bundle-ID namespaced), Ed25519-signed update manifests, staged downloads (`OnLaunch`/`OnQuit`/`Manual`) + progress events + automatic `RollbackRegistry`
- **WASM plugin mesh & first-party plugins**: on-demand `PluginBroker` + fuel-bounded `PluginWorker` (`wasmtime` 21) with per-plugin manifests, three official WASM plugins (**`ferrum-plugin-fs`**, **`ferrum-plugin-sqlite`**, **`ferrum-plugin-kv`**), and npm plugin auto-discovery
- **Typed JS SDK & contract checks**: `@ferrumite/api` TypeScript modules + hardened `shim.js` (`test_drift.js` + `test_shim_isolation.js`), static `ferrum-bridge-contract` source analyzer, stable v0.2 `ferrum-api` Rust allowlist tests
- **CLI & CI gates**: `ferrumite-cli` (`new`, `build --with-plugins`, `dev`, `bundle` for Linux AppImage/Snap/Flatpak/tar.gz, macOS DMG/codesign/notarize/App Sandbox, Windows NSIS/MSIX/signtool, `generate-key`, `sign-update`); CI with `cargo fmt --check`, `cargo clippy -- -D warnings`, workspace tests, and a Linux AppImage golden-path build job

### Partial / known gaps

- **OS sandbox platform gaps**: Linux `unshare` lacks `CLONE_NEWUSER` (requires `CAP_SYS_ADMIN` for strict mode); macOS SBPL backend in `ferrum-sandbox/src/macos.rs` has a `lib.rs` symbol mismatch, commented `(deny default)` header, and missing `CommandExt`/re-exec guard; Windows `ProcessMemoryLimit` does not yet set `JOB_OBJECT_LIMIT_PROCESS_MEMORY` in `LimitFlags`; `SandboxAttestation` is sent only by `--type=app` today (not `plugin-broker` or `plugin-worker`)
- **CSP on `ferrum://`**: HTTP `Content-Security-Policy` headers are set by `asset_server.rs` (localhost HTTP mode), while `FerrumProtocolHandler` (`ferrum://`) does not yet inject a `Content-Security-Policy` response header
- **JS-side binary/SHM copy overhead**: `ferrum-shm` / `ferrum-shm-bridge` use real OS shared memory on the Rust/IPC side, but JS `shm:read` / `shm:write` commands currently pass base64 over JSON invoke, and binary events hex-encode bytes into JS `evaluate_javascript` rather than direct zero-copy `ArrayBuffer` mapping
- **Headless smoke VM stub**: `packages/test/test_ui_smoke.js` currently enumerates 0 channels in its VM stub (missing `setTimeout`/`encodeURIComponent` globals); real JS↔TS contract parity is enforced by `packages/api/test_drift.js` and `packages/test/test_shim_isolation.js`
- **Servo web compatibility**: heavy modern SPAs, WebRTC, and media-intensive apps remain **engine-limited** compared to Chromium (see [docs/supported_web_stacks.md](docs/supported_web_stacks.md))
- **Invoke wire transport**: uses locked `POST http://ferrum.invoke/?payload=...` (64 KiB cap) because Servo 0.3 does not yet expose raw request bodies or native host↔DOM message ports (tracked upstream in [servo/servo#35665](https://github.com/servo/servo/issues/35665), consolidating [servo/servo#47370](https://github.com/servo/servo/issues/47370), with active PR [servo/servo#50462](https://github.com/servo/servo/pull/50462))
- **Multi-OS installer CI proof**: Linux AppImage is built and asserted in CI, while macOS signed/notarized DMG and Windows signed NSIS/MSIX pipelines are implemented in CLI but not yet gated on live signing certificates in CI
- **Optional GPU process split**: App owns rendering/GPU today; dedicated GPU process protocol types are reserved for future opt-in isolation
- **Ecosystem size**: 3 official WASM plugins ship in tree, far smaller than the Tauri/Electron plugin ecosystems

### Future scope

- Dedicated optional GPU process split
- Native message-channel or request-body invoke transport once exposed by upstream Servo
- Signed macOS/Windows installer CI proof and store distribution workflows
- Plugin marketplace / signed WASM distribution and broader first-party plugin set
- Deeper Vite HMR integration and remote-URL apps with strict default-deny CSP
- Mobile (iOS / Android) if/when windowing + engine allow

---

## Performance & footprint

Ferrumite ships a full engine, so empty-app size and RSS sit **between Tauri (system WebView) and Electron (Chromium)** in principle.

| Metric | Directional expectation |
|---|---|
| Install size | Tens of MB (Servo + app), not few-MB Tauri |
| Idle RSS | Higher than WKWebView; typically lower than full Chromium-class apps |
| Cold start | Sensitive to Servo + helper spawn |

**No formal public benchmark suite is checked into this tree as a CI gate.** Treat any absolute numbers elsewhere as non-authoritative until measured on your hardware and UI. Prefer measuring `cargo run -p minimal --release` and your real frontend.

---

## Project layout

```
ferrumite/
├── crates/
│   ├── ferrum-api/              # stable v0.2 public Rust API (App, AppBuilder, asset server)
│   ├── ferrum-bridge-contract/  # static JS↔Rust invoke channel & shim drift analyzer
│   ├── ferrum-config/           # live-reloading ConfigStore + OS-keyring SecretStore
│   ├── ferrum-core/             # Main daemon, IPC router, enforcer, app_process, ferrum://, plugins
│   ├── ferrum-helper/           # multi-role child (--type=app|plugin-broker|plugin-worker)
│   ├── ferrum-ipc-protocol/     # MessageHeader + IPC payload definitions
│   ├── ferrum-macro/            # #[command] and #[ferrum_plugin] proc-macros
│   ├── ferrum-net/              # scoped proxy client / PAC / no_proxy
│   ├── ferrum-os/               # native dialogs, clipboard, notifications, shell
│   ├── ferrum-plugin-api/       # shared types for plugin authors + host
│   ├── ferrum-process-registry/ # supervised child processes + per-OS tree kill
│   ├── ferrum-sandbox/          # Linux / macOS / Windows sandbox profiles + attestation
│   ├── ferrum-shm/              # low-level OS shared-memory primitives
│   ├── ferrum-shm-bridge/       # DashMap-backed typed SHM segment bridge
│   ├── ferrum-single-instance/  # single-instance lock + deep-link forwarding
│   └── ferrum-updater/          # Ed25519-signed manifests, staging, RollbackRegistry
├── plugins/
│   ├── ferrum-plugin-fs/        # official filesystem WASM plugin
│   ├── ferrum-plugin-kv/        # official persistent JSON key-value WASM plugin
│   └── ferrum-plugin-sqlite/    # official SQLite WASM plugin
├── packages/
│   ├── api/                     # @ferrumite/api TypeScript SDK + shim.js + drift test
│   └── test/                    # @ferrumite/test headless UI smoke + shim isolation tests
├── examples/
│   ├── minimal/                 # single-window smoke-test app (IPC + #[command])
│   └── capability-demo/         # multi-window + capability-gated invoke demo
├── cli/                         # ferrumite-cli (new / build / dev / bundle / sign-update / generate-key)
├── schemas/
│   └── ferrum.config.schema.json # JSON Schema for ferrum.config.json
├── docs/                        # feature, security, API, and operations guides (23 docs)
├── run_smoke.sh                 # one-command minimal example smoke runner
└── ferrum.config.template.json  # secure-default config template (copy per app)
```

---

## Documentation

| Doc | Topic |
|---|---|
| [docs/public_api.md](docs/public_api.md) | Stable v0.2 Rust public API allowlist (`ferrum-api`) |
| [docs/security_model.md](docs/security_model.md) | Layered security model, navigation/IPC allowlists, CSP, error envelopes |
| [docs/permissions.md](docs/permissions.md) | Capability identifier catalogue and allow/deny rule syntax |
| [docs/sandbox_privileges.md](docs/sandbox_privileges.md) | Per-platform kernel sandbox profiles and runtime attestation |
| [docs/supply_chain.md](docs/supply_chain.md) | Servo/dependency pin policy and CVE upgrade playbook |
| [docs/supported_web_stacks.md](docs/supported_web_stacks.md) | Supported UI stacks and Servo compatibility matrix |
| [docs/standard_plugins.md](docs/standard_plugins.md) | First-party WASM plugins (`fs`, `sqlite`, `kv`) |
| [docs/application_lifecycle.md](docs/application_lifecycle.md) | Graceful shutdown, `before-exit` events, and `app:relaunch` |
| [docs/window_api.md](docs/window_api.md) | Capability-based window control and multi-window patterns |
| [docs/startup_window_visibility.md](docs/startup_window_visibility.md) | Lazy-spawning and first-frame window reveal |
| [docs/splash_screen_integration.md](docs/splash_screen_integration.md) | Splashscreen → first-frame → main window handoff |
| [docs/configuration_engine.md](docs/configuration_engine.md) | `ferrum.config.json` configuration engine |
| [docs/invoke_error_handling.md](docs/invoke_error_handling.md) | `Result<T, E>` and `InvokeError` propagation across JS ↔ Rust |
| [docs/asynchronous_event_api.md](docs/asynchronous_event_api.md) | Bidirectional async event bus (`emit`, `listen`, targeted events) |
| [docs/binary_events.md](docs/binary_events.md) | Binary event wire format (`ArrayBuffer` delivery) |
| [docs/http_fetch.md](docs/http_fetch.md) | Capability-gated, SSRF-protected host HTTP client |
| [docs/filesystem_watchers.md](docs/filesystem_watchers.md) | Capability-gated native filesystem watchers (`fs.watch`) |
| [docs/keyboard_shortcuts.md](docs/keyboard_shortcuts.md) | Global and per-window keyboard shortcuts |
| [docs/preload_css.md](docs/preload_css.md) | Preloading custom CSS stylesheets from Rust |
| [docs/single_instance_and_deep_links.md](docs/single_instance_and_deep_links.md) | Single-instance locking and custom URL scheme forwarding |
| [docs/auto_updater.md](docs/auto_updater.md) | Ed25519-signed manifests, update channels, and rollback |
| [docs/developer_cli.md](docs/developer_cli.md) | `ferrumite-cli` scaffolding, dev server, bundling, and signing |
| [docs/install_layout.md](docs/install_layout.md) | Dual-binary install layout (main executable + `ferrum-helper`) |

---

## Roadmap

### Near term (productization)

- Extend golden-path CI bundle verification from Linux AppImage to signed/notarized macOS DMG and Windows MSIX/NSIS
- Expand Servo compatibility testing and reference templates for supported UI stacks
- Keep tightening `@ferrumite/api` TypeScript definitions and bridge-contract coverage
- Wire `SandboxAttestation` reporting for `plugin-broker` and `plugin-worker` alongside `app`

### Medium term (Tauri-class simple apps)

- Native message-channel (`MessagePort`) invoke transport once upstream [servo/servo#35665](https://github.com/servo/servo/issues/35665) / [servo/servo#50462](https://github.com/servo/servo/pull/50462) lands in a Servo release
- Optional dedicated GPU process split
- Richer Vite HMR dev workflow against the running host
- Broader first-party WASM plugin catalog beyond `fs`, `sqlite`, and `kv`

### Longer term (category depth)

- Electron-class apps where Servo (or a future engine strategy) meets web-compat needs
- Plugin marketplace and signed WASM artifact distribution
- Remote-loaded URLs with strict default-deny CSP
- Mobile ports if/when windowing + engine allow

---

## Contributing

Contributions are welcome — especially from people who have shipped Tauri, Electron, or Wails apps and can keep claims honest against code.

### Development setup

```bash
# Prereqs: Rust 1.85+ (2024 edition), Bun. On Debian/Ubuntu-like systems:
sudo apt install build-essential libssl-dev libgtk-3-dev \
                 libxcb-shape0-dev libxcb-xfixes0-dev lld xvfb

git clone <this-repo>
cd ferrumite
make hooks       # enable .githooks/pre-commit
make build-dev
make test
./run_smoke.sh   # boots the minimal example window
```

### CI quality gates & workflow

See [COMMIT_RULES.md](COMMIT_RULES.md) for the full commit checklist and hook policy. Run `make precommit` before committing (or enable `.githooks/pre-commit` once per clone via `make hooks`).

1. **One problem per PR / commit** when possible.
2. **Formatting & Clippy (hard CI gates):**
   ```bash
   make fmt-check
   make clippy
   ```
3. **Rust build & tests:**
   ```bash
   make check
   make test-rust   # auto-wraps with xvfb-run -a when headless on Linux
   ```
4. **JS bridge contract, drift & isolation checks (Bun):**
   ```bash
   make test-js     # runs ferrum-bridge-manifest, test_drift.js, test_ui_smoke.js, test_shim_isolation.js
   ```
5. **Smoke boot:** `make run-release` (`examples/minimal`) should boot cleanly without panic or handshake stall.
6. **Human-readable commits:** follow [COMMIT_RULES.md](COMMIT_RULES.md) (single-line headline, clear what/why, no emoji spam or trailers).
7. Prefer **`cargo add` / `cargo update`** over hand-editing `Cargo.lock`, and **`bun`** for all JS/TS commands.

### Coding conventions

- **Edition 2024**; keep `unsafe` localized and justified.
- Prefer **`parking_lot::Mutex`** in sync host paths; do not hold `tokio::sync::Mutex` across unexpected boundaries.
- **Never `block_on` inside an already-running Tokio runtime** from sync contexts that re-enter the runtime.
- Cross-crate IPC types live in **`ferrum-ipc-protocol`**.
- OS gates via **`#[cfg(target_os = "...")]`** and platform modules under `ferrum-sandbox`, `ferrum-process-registry`, and `ferrum-single-instance`.
- Comments explain **why**, not restating the code.

### Adding a crate

1. Define the boundary (who depends on it, what stays out).
2. `cargo new --lib crates/<name>` and add to workspace `members` in `Cargo.toml`.
3. Keep the crate `cargo clippy -- -D warnings` clean with a minimal surface.

### Adding a plugin

Plugins are `wasm32-wasip1` modules under `plugins/<name>/`:

1. Build a `.wasm` loadable by `ferrum-helper --type=plugin-worker`.
2. Use the standard plugin ABI (`__ferrum_abi_invoke` / `ferrum-plugin-api`) — no free host imports.
3. Declare explicit capabilities in `ferrum.config.json` and exercise a broker round-trip in tests.

Published npm plugins are mounted automatically during `ferrumite-cli build`. Packages named `@ferrumite/plugin-*` or `ferrumite-plugin-*` can declare their artifact in `package.json`:

```json
{
  "name": "@ferrumite/plugin-sql",
  "ferrumite": {
    "plugin": {
      "wasm": "dist/plugin_sql.wasm"
    }
  }
}
```

Ferrumite discovers the installed package in `node_modules`, confines the resolved `.wasm` path to that package, and adds an idempotent plugin instance to `ferrum.config.json`. Newly discovered plugins receive no permissions by default; applications must grant explicit scopes.

### Docs

- User-facing guides live in `docs/<feature>.md`.
- Keep `README.md` feature lists, status tables, and links aligned with the code (prefer "implemented / partial / future").

### Security disclosures

For security bugs, prefer a private channel over a public issue until a fix is ready. Coordinate disclosure responsibly.

### License

By contributing, you agree contributions are dual-licensed under **MIT OR Apache-2.0**.

---

## License

Ferrumite is dual-licensed under your choice of:

* [MIT](LICENSE-MIT)
* [Apache-2.0](LICENSE-APACHE)

---

## Acknowledgements

Built on:

* [Servo](https://servo.org/) and [webrender](https://github.com/servo/webrender)
* [wasmtime](https://wasmtime.dev/)
* [winit](https://github.com/rust-windowing/winit)
* [ipc-channel](https://github.com/servo/ipc-channel)
* [axum](https://github.com/tokio-rs/axum) / [tower-http](https://github.com/tower-rs/tower-http)
* [tray-icon](https://github.com/tauri-apps/tray-icon), [muda](https://github.com/tauri-apps/muda), [window-vibrancy](https://crates.io/crates/window-vibrancy)
* [rfd](https://github.com/PolyMeilex/rfd), [arboard](https://github.com/1Password/arboard), [notify-rust](https://github.com/hoodie/notify-rust)

<div align="center">

**Ferrumite** — Rust host, shipped renderer, sandbox-minded plugins. Early, ambitious, code-first.

</div>
