<div align="center">

# Ferrumite

**A cross-platform desktop framework with a shipped renderer (Servo + webrender), multi-process isolation, and sandboxed WASM plugins — Rust host, HTML/CSS/JS UI.**

[![License: MIT OR Apache-2.0](https://img.shields.io/badge/License-MIT%20OR%20Apache--2.0-blue.svg)](LICENSE-MIT)
[![Rust 2024](https://img.shields.io/badge/rust-2024-orange.svg)](https://doc.rust-lang.org/edition-guide/rust-2024/)
[![Status](https://img.shields.io/badge/status-0.2.0%20productizing-informational.svg)](#-current-status)
[![Platforms](https://img.shields.io/badge/platforms-Linux%20%7C%20macOS%20%7C%20Windows-success)](#-cross-platform)
[![Renderer](https://img.shields.io/badge/renderer-Servo%20%2B%20webrender-9b6a4d)](#-architecture)

**Ferrumite is a Rust-first desktop framework that ships its own HTML/CSS/JS engine and runs third-party plugin code in fuel-bounded WASM workers under OS sandbox profiles.** The host architecture is further along than packaging, DX, and web-engine parity with Electron/Tauri.

[Quick start](#-quick-start) · [Current status](#-current-status) · [Architecture](#-architecture) · [vs Tauri / Electron](#-ferrumite-vs-tauri-2x-vs-electron) · [Roadmap](#-roadmap) · [Contributing](#-contributing)

</div>

---

## Table of Contents

1. [What is Ferrumite?](#-what-is-ferrumite)
2. [Why does it exist?](#-why-does-it-exist)
3. [Current status](#-current-status)
4. [Quick Start](#-quick-start)
5. [Architecture](#-architecture)
6. [JavaScript surface](#-javascript-surface)
7. [Isolation & Security](#-isolation--security)
8. [Ferrumite vs. Tauri 2.x vs. Electron](#-ferrumite-vs-tauri-2x-vs-electron)
9. [Cross-platform](#-cross-platform)
10. [Features](#-features)
11. [Performance & footprint](#-performance--footprint)
12. [Project layout](#-project-layout)
13. [Documentation](#-documentation)
14. [Roadmap](#-roadmap)
15. [Contributing](#-contributing)
16. [License](#-license)

---

## What is Ferrumite?

Ferrumite is an opinionated, Rust-native framework for building cross-platform desktop applications. It pairs a Rust **main process** with a Rust-built **renderer** (Servo + webrender) and an optional **WASM plugin host** (wasmtime). The renderer is **shipped with the app**, so rendering does not depend on each Linux distro’s WebKitGTK version.

It is designed for: **Rust backend + HTML/CSS/JS frontend**, with a hard wall between untrusted plugin code and the host.

It is **not** Electron and **not** Tauri. The three frameworks look similar at a glance but occupy different parts of the design space (see [comparison](#-ferrumite-vs-tauri-2x-vs-electron)).

**Maturity note:** workspace version is **0.1.0**. Framework skeleton (multi-process, IPC, enforcer, OS bridge, updater) is substantial; productization (installers, typed JS package, ecosystem, multi-OS CI proof) is early. See [architecture.md](architecture.md) for the code-backed problem inventory and 10-day plan.

---

## Why does it exist?

Three problems the existing frameworks do not solve together:

1. **Linux renderer consistency.** WebKitGTK versions vary across distros. An app built on system WebViews can look different on the user’s machine than on the dev box. **Ferrumite ships Servo + webrender**, trading size for identical engine version everywhere (Electron’s idea, Rust engine).

2. **Third-party plugin isolation.** Extension marketplaces need untrusted code. Node modules in Electron often share too much privilege; Rust crates in Tauri compile into the host with no WASM sandbox. **Ferrumite’s plugin model is WASM-first** (wasmtime), fuel-bounded, with optional OS sandbox profiles and a capability enforcer.

3. **Rust-shaped host, JS-shaped UI.** Backend and OS bridge stay in Rust; UI stays web. Frontend is plain HTML/CSS/JS served by an embedded `axum` asset server (`ferrum.config.json` → local dist).

---

## Current status

| Area | Reality (code) |
|---|---|
| **Hello window + invoke** | Working path: Main → `ferrum-helper --type=app` → winit + Servo + injected `window.ferrum` |
| **Process model** | **4 roles in use**: Main, App, PluginBroker, PluginWorker. GPU/renderer split is **reserved in protocol**, not a separate process today |
| **OS APIs** | Dialogs (`rfd`), clipboard (`arboard`), notifications (`notify-rust`), shell open — **implemented** in `ferrum-os` |
| **Security** | Capability enforcer + navigation allowlist + CSP `default-src 'self'` + asset bearer token. Kernel sandbox is **`strict` by default** (P-02: aborts boot on apply failure); set `"sandbox": "best_effort"` in `ferrum.config.json` for unprivileged dev/CI, or `FERRUMITE_SKIP_SANDBOX=1` to bypass entirely |
| **JS package** | `packages/api` is a thin TypeScript façade over the injected shim (~130 LOC). Real surface lives in `INJECTED_SHIM` inside `ferrum-core` |
| **CLI / bundle** | `ferrumite new|build|dev|bundle` exists; installers are **scaffolding** (tar.gz + optional appimagetool / makensis / codesign) |
| **vs shipping Electron** | Not a drop-in replacement for Chromium-class apps (Servo web-compat is the gate) |
| **vs shipping Tauri 2** | Closer on Rust host shape; behind on DX, packaging maturity, and ecosystem |

**Honest one-liner:** framework skeleton + multi-process model + capability enforcer + updater crypto are real and code-backed; packaging / typed JS / multi-OS CI proof are the open work tracked in [architecture.md](architecture.md).

---

## Quick Start

> **Prerequisite**: Rust 1.85+ (2024 edition), `cargo`. On Linux: `libgtk-3-dev`, `libxcb-shape0-dev`, `libxcb-xfixes0-dev`, `libssl-dev` (and typical build tools).

### Run the minimal example

```bash
git clone <this-repo>
cd ferrumite
cargo build --release -p ferrum-api -p ferrum-helper
cargo run --release -p minimal
```

Main spawns `ferrum-helper --type=app`, which owns the OS window and Servo. The example's UI assets come from `examples/minimal/ui/` via the embedded asset server.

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

Optional CLI scaffolder (from `cli/`):

```bash
cargo run -p ferrumite -- new myapp   # binary name depends on cli package
# or after install: ferrumite new myapp
```

---

## Architecture

```
┌──────────────────────────────────────────────────────────────────┐
│                       Ferrumite application                       │
│                                                                    │
│  ┌──────────────┐                ┌──────────────────────────────┐  │
│  │   Frontend   │   IPC bridge   │   Rust backend (Main)        │  │
│  │ HTML/CSS/JS  │  ─────────────►│  - #[command] handlers       │  │
│  │  (Servo +    │  ◄─────────────│  - capability enforcer       │  │
│  │   webrender) │   events       │  - tray, updater, fs, OS     │  │
│  └──────────────┘                └────────┬─────────────────────┘  │
│                                            │                       │
│                          ┌─────────────────┼──────────────────┐    │
│                          ▼                 ▼                  ▼    │
│                  ┌──────────────┐ ┌──────────────┐ ┌──────────────┐│
│                  │ App process  │ │ PluginBroker │ │ PluginWorker ││
│                  │ (window +    │ │ (multi-WASM  │ │ (per-WASM    ││
│                  │  Servo)      │ │  supervisor) │ │  sandbox)    ││
│                  │              │ │              │ │              ││
│                  │ SBPL/Job/    │ │ SBPL/Job/    │ │ SBPL/Job/    ││
│                  │ seccomp*     │ │ seccomp*     │ │ seccomp*     ││
│                  └──────────────┘ └──────┬───────┘ └──────┬───────┘│
│                                         │ spawns         │ runs   │
│                                         └────────────────┘        │
│                                            WASM (wasmtime)         │
└──────────────────────────────────────────────────────────────────┘
* Sandbox application is best-effort; capability enforcement on Main remains the primary gate.
```

### Processes in use today

| Process | Binary / role | Sandbox profile |
|---|---|---|
| **Main** | `ferrum-api` / your app binary | Trusted (no sandbox) |
| **App** | `ferrum-helper --type=app` | Renderer-grade |
| **PluginBroker** | `ferrum-helper --type=plugin-broker` | PluginBroker |
| **PluginWorker** | `ferrum-helper --type=plugin-worker` | PluginWorker (strictest) |

**GPU / dedicated renderer process:** message types exist in `ferrum-ipc-protocol`; helper `--type=renderer` / `--type=gpu` are **legacy and rejected**. Renderer and GPU currently share the App process.

Inter-process communication uses a typed `MessageHeader` + JSON payload over `ipc-channel`, routed by process identity. Large buffers can go through the shared-memory bridge (`ferrum-shm` / `ferrum-shm-bridge`).

JS → Rust invoke is currently bridged via the injected user script and a console-message channel into the App process (not a Chromium-style native IPC port).

---

## JavaScript surface

**Backend is Rust-first; most app UI code can still be JS.** The live API is `window.ferrum.*` injected as `INJECTED_SHIM` in the App process. Optional package: `packages/api` (thin wrappers).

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

// HTTP (capability-gated host fetch)
await window.ferrum.http.fetch("https://api.example.com", { method: "GET" });
```

### The split, concretely

| You write this in JS | You write this in Rust |
|---|---|
| UI (React/Vue/Svelte/vanilla — **if Servo supports your stack**) | `#[command]` / `invoke_handler` handlers |
| DOM, layout, app state | Capability rules in `ferrum.config.json` / enforcer |
| `window.ferrum.*` calls | Updater keys, sandbox policy, plugin broker config |
| Events, drag-drop handlers | Anything that must touch the OS beyond the built-in bridge |

**Caveat:** “any web framework” is **aspirational** and depends on **Servo web compatibility**, not only Ferrumite glue. Validate your UI stack on Servo before committing a product. See the [Supported Web Stacks](docs/supported_web_stacks.md) matrix.

---

## Isolation & Security

Threat model for plugins: **worst-case untrusted `.wasm`**. Host code and config still trust Main.

### Layers

1. **Process isolation** — PluginWorker is a separate OS process; broker supervises crashes.
2. **WASM fuel** — wasmtime fuel budget traps runaway guests.
3. **Capability gating** — `CentralizedCapabilityEnforcer` (default deny, path/URL rules, plugin tokens).
4. **OS sandbox profiles** (Linux seccomp / macOS SBPL / Windows Job + integrity) — applied in the helper **when possible**; failure does not abort the process (capability layer still applies).
5. **Navigation allowlist + CSP** on the asset server; local assets can require a per-boot bearer token.

### Per-profile sandbox summary

| Profile | Linux | macOS | Windows |
|---|---|---|---|
| **Renderer / App** | namespaces + seccomp allowlist (where applied) | `sandbox-exec` SBPL schemes | Job Object + Medium integrity |
| **Gpu** (reserved) | broader dup/EGL-oriented profile | Metal/IOKit-oriented | Job Object (no UIRestrictions) |
| **PluginBroker** | + clone/exec/wait for workers | + process-exec for helper | Medium integrity |
| **PluginWorker** | tightest (no network/exec intent) | tightest deny network/exec | **Low** integrity + UIRestrictions |

A compromised plugin **should not** freely network, exec, or open paths outside granted capabilities—**when** sandbox apply succeeds **and** host capabilities are correctly configured. Treat both as required for production threat models.

---

## Ferrumite vs. Tauri 2.x vs. Electron

### Design space (not a maturity claim)

| | **Ferrumite (0.1)** | **Tauri 2.x** | **Electron** |
|---|---|---|---|
| Backend | Rust | Rust | JavaScript / TypeScript |
| Renderer | **Servo + webrender (shipped)** | OS WebView | Chromium (shipped) |
| Plugin model | **WASM (sandboxed) + host enforcer** | Rust crates / plugins | Node / utility processes |
| Processes (typical) | **4 active** (Main/App/Broker/Worker); GPU split planned | Host + WebView | Main + renderer (+ gpu/utility) |
| JS UI support | Via Servo (subset of the full web) | Mature OS WebViews | Full Chromium web |
| Mobile | Future | First-class | Limited / third-party |
| Bundle size (empty, order of magnitude) | Tens of MB (shipped engine) | Few MB | ~100 MB class |
| Linux rendering consistency | Same engine binary everywhere | WebKitGTK-dependent | Same Chromium everywhere |
| Auto-updater | Signed manifests + **`RollbackRegistry`** path | Mature ecosystem tooling | Mature ecosystem tooling |
| Default-deny capabilities | Yes (host enforcer) | Yes | Opt-in / app-dependent |
| Ecosystem / plugins | **Minimal** (e.g. `ferrum-plugin-fs`) | Large | Huge |
| Production readiness | **Early** | Production | Production |

### When to pick each (honest)

| **Pick Ferrumite if…** | **Pick Tauri 2.x if…** | **Pick Electron if…** |
|---|---|---|
| You want a **shipped Rust renderer** and multi-process host design and accept early tooling | You need **mature DX, mobile, plugins, installers today** | Team is **JS-only** or needs **full Chromium** APIs |
| You are building **extension isolation** around WASM and can invest in the framework | Bundle size and OS WebView are acceptable | Porting an existing Electron app |
| You are prototyping / internal tools on a **Servo-safe** UI | You want the best small-team ship path now | You need Chrome-level web compatibility |

For a pillar-by-pillar view of what is real vs aspirational, see **[architecture.md](architecture.md)**.

---

## Cross-platform

Code is written for **Linux, macOS, and Windows**. Depth of production proof varies by platform; treat multi-OS signed shipping as a roadmap item, not a finished guarantee.

| | **Linux** | **macOS** | **Windows** |
|---|---|---|---|
| Renderer | Servo + webrender | Servo + webrender | Servo + webrender |
| Sandbox | `unshare` + seccomp (best-effort) | SBPL / `sandbox-exec` (best-effort) | Job Object + integrity (best-effort) |
| Windowing | winit | winit | winit |
| Asset server | axum + tower-http | axum + tower-http | axum + tower-http |
| Native dialogs | `rfd` (platform backends) | `rfd` | `rfd` |
| Clipboard | `arboard` | `arboard` | `arboard` |
| Notifications | `notify-rust` | `notify-rust` | `notify-rust` |
| Auto-update | `ferrum-updater` + rollback registry | same | same |
| IPC | `ipc-channel` | `ipc-channel` | `ipc-channel` |
| Single-instance / deep links | Unix impl | Unix impl | Windows impl |

Rendering is **the same engine version** on every machine because Servo ships with the app (same trade-off class as Electron shipping Chromium).

---

## Features

### Implemented in tree (0.1)

- Multi-process App helper (winit 0.30 + Servo `WindowRenderingContext`)
- Multi-window create/close/destroy, min/max, show/hide, focus, title, decorations, center, vibrancy
- Navigation helpers: go-back / go-forward / reload
- Window state persistence (geometry / maximized)
- Splashscreen close invoke + JS shim
- Tray init / tooltip + menu bridge (`muda` / tray-icon)
- Global shortcuts (`global-hotkey`) + in-window shortcut manager
- Capability enforcer + `gated_invoke_handler` + `#[command]` macro (`Option<T>`)
- File watch (`fs:watch` / `fs:unwatch`); FS plugin for list/read/write/stat
- OS: notifications, open/save/folder/message dialogs, clipboard text/image, shell openUrl/openPath/showInFolder
- Process registry: spawn, list, kill, kill-tree, stdout/stderr events (incl. chunk mode)
- HTTP: capability-scoped `http:fetch` via `ferrum-net` / proxy registry (PAC, no_proxy, scopes)
- Config store + secret store + change events
- Shared-memory bridge for bulk payloads
- Single-instance + deep-link forwarding
- Auto-updater path: check / download / apply / cancel + progress events + rollback registry
- Embedded asset server (axum) with CSP and per-boot bearer gating
- WASM plugin broker/worker (wasmtime 21) + sample `ferrum-plugin-fs`
- CLI: `new`, `build`, `dev`, `bundle` (staging + archive; optional external packagers)
- Docs under `docs/` for window, splash, updater, config, IPC, shortcuts, etc.

### Partial / known gaps

- GPU process split (not live; App owns rendering)
- Kernel sandbox apply may fail open (process continues)
- JS invoke via console bridge (works; not as robust as native ports)
- `@ferrumite/api` TypeScript package is thin; types incomplete
- Tray runtime `set-icon` still limited (procedural icon path)
- Packaging: not a full Electron Builder / `tauri-cli` equivalent
- macOS App Sandbox via entitlements (SBPL path first)
- First-party persistence plugins: SQLite and persistent JSON key-value storage
- Servo web-compat for heavy modern SPAs / WebRTC / media — **engine-limited**

### Future scope

- Mobile (iOS / Android)
- Store distribution templates (App Store, Play, MSIX, snap, flatpak, …)
- Remote-loaded URLs with strict default-deny CSP
- Plugin marketplace / signed WASM distribution
- Deeper Tauri-compatible JS API surface and Vite HMR workflow

---

## Performance & footprint

Ferrumite ships a full engine, so empty-app size and RSS sit **between Tauri (system WebView) and Electron (Chromium)** in principle.

| Metric | Directional expectation |
|---|---|
| Install size | Tens of MB (Servo + app), not few-MB Tauri |
| Idle RSS | Higher than WKWebView; typically lower than full Chromium class apps |
| Cold start | Sensitive to Servo + multi-process spawn |

**No formal public benchmark suite is checked into this tree as a CI gate.** Treat any absolute numbers elsewhere as non-authoritative until measured on your hardware and UI. Prefer measuring `cargo run -p ferrum-api --release` and your real frontend.

---

## Project layout

```
ferrumite/
├── crates/
│   ├── ferrum-api/              # user-facing facade (AppBuilder, App, asset server)
│   ├── ferrum-core/             # Main loop, IPC router, app_process, plugins, commands
│   ├── ferrum-helper/           # multi-role child (--type=app|plugin-broker|plugin-worker)
│   ├── ferrum-ipc-protocol/     # MessageHeader + payload enums
│   ├── ferrum-sandbox/          # Linux / macOS / Windows sandbox profiles
│   ├── ferrum-config/           # config + secret stores
│   ├── ferrum-updater/          # signed manifest, staging, rollback
│   ├── ferrum-process-registry/ # supervised child processes
│   ├── ferrum-runtime/          # runtime helpers / bindings placeholder
│   ├── ferrum-net/              # proxy client / PAC / no_proxy
│   ├── ferrum-os/               # dialogs, clipboard, notifications, shell
│   ├── ferrum-shm/              # shared-memory primitives
│   ├── ferrum-shm-bridge/       # typed shm bridge
│   ├── ferrum-single-instance/  # single-instance + deep links
│   ├── ferrum-macro/            # #[command] proc-macro
│   └── ferrum-plugin-api/       # types for plugin authors + host
├── plugins/
│   └── ferrum-plugin-fs/        # sample filesystem plugin
├── packages/
│   ├── api/                     # TypeScript façade over window.ferrum
│   └── test/                    # headless JS shim + drift tests
├── examples/
│   ├── minimal/                 # smoke-test app: IPC + single window
│   └── capability-demo/         # multi-window + capability-gated invoke (P-37)
├── cli/                         # ferrumite CLI (new / build / dev / bundle)
├── docs/                        # feature guides
├── architecture.md              # problem inventory + 10-day productization plan
└── ferrum.config.template.json  # secure-default config template (copy per app)
```

---

## Documentation

| Doc | Topic |
|---|---|
| [architecture.md](architecture.md) | Problem inventory, 10-day productization plan, framework decisions |
| `docs/window_api.md` | Window config, multi-window patterns |
| `docs/splash_screen_integration.md` | Splash → first-frame → swap |
| `docs/auto_updater.md` | Manifests, channels, rollback |
| `docs/configuration_engine.md` | `ferrum.config.json` |
| `docs/invoke_error_handling.md` | JS ↔ Rust errors |
| `docs/keyboard_shortcuts.md` | Global + per-window shortcuts |
| `docs/preload_css.md` | Injected shim / preload CSS |
| `docs/single_instance_and_deep_links.md` | Deep links, secondary instance |
| `docs/asynchronous_event_api.md` | Events / emit |
| `docs/binary_events.md` | Binary event wire format |
| `docs/startup_window_visibility.md` | First-frame reveal |
| `docs/supported_web_stacks.md` | Supported UI stacks & Servo matrix |
| `docs/developer_cli.md` | CLI commands |

---

## Roadmap

Aligned with architecture reality and [architecture.md](architecture.md) status.

### Near term (productization)

- Harden multi-OS CI (Linux / macOS / Windows build + smoke boot)
- Expand typed `packages/api` and document the full `window.ferrum` surface
- Packaging templates: AppImage / NSIS / `.app` beyond scaffolding
- Tray runtime icon; sandbox apply metrics / fail policies for production
- Servo compat checklist for supported UI stacks

### Medium term (Tauri-class simple apps)

- GPU process split (optional)
- Stronger native invoke channel (replace console bridge)
- Vite / HMR workflow against running host
- Broader first-party plugins beyond FS, SQLite, and KV
- Apple entitlements path alongside SBPL

### Longer term (category depth)

- Electron-class apps only where Servo (or a future engine strategy) is enough
- Plugin marketplace / signed WASM distribution
- Remote URLs with default-deny CSP
- Mobile ports if/when windowing + engine allow

---

## Contributing

Contributions are welcome—especially from people who have shipped Tauri, Electron, or Wails apps and can keep claims honest against code.

### Development setup

```bash
# Prereqs: Rust 1.85+ (2024 edition). On Debian/Ubuntu-like systems:
sudo apt install build-essential libssl-dev libgtk-3-dev \
                 libxcb-shape0-dev libxcb-xfixes0-dev lld

git clone <this-repo>
cd ferrumite
cargo build --workspace --all-targets
cargo test  --workspace
cargo run -p minimal --release   # boots the minimal example window
```

### Workflow

1. **One problem per PR** when possible.
2. **`cargo check --workspace --all-targets`** clean before review.
3. **`cargo test --workspace`** green for code you touch; add tests with new logic.
4. **`cargo run -p minimal`** should boot without panic / handshake stall.
5. **Conventional commits**, one-line messages (`feat:`, `fix:`, `docs:`, …).
6. Prefer **`cargo add` / `cargo update`** over hand-editing lockfile dependency graphs.
7. **`cargo fmt`** and **`cargo clippy`** before push when practical.

### Coding conventions

- **Edition 2024**; keep `unsafe` localized and justified.
- Prefer **`parking_lot::Mutex`** in sync host paths; do not hold `tokio::sync::Mutex` across unexpected boundaries.
- **Never `block_on` inside an already-running Tokio runtime** from sync contexts that re-enter the runtime.
- Cross-crate IPC types live in **`ferrum-ipc-protocol`**.
- OS gates via **`#[cfg(target_os = "...")]`** and platform modules under sandbox / process-registry / single-instance.
- Comments explain **why**, not restating the code.

### Adding a crate

1. Define the boundary (who depends on it, what stays out).
2. `cargo new --lib crates/<name>` and add to workspace `members`.
3. Keep the crate warning-clean with minimal surface.

### Adding a plugin

Plugins are WASM modules under `plugins/<name>/`:

1. Build a `.wasm` loadable by `ferrum-helper --type=plugin-worker`.

Published npm plugins are mounted automatically during `ferrumite build`. Packages named
`@ferrumite/plugin-*` or `ferrumite-plugin-*` can declare their artifact in `package.json`:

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

Ferrumite discovers the installed package in `node_modules`, confines the resolved `.wasm`
path to that package, and adds an idempotent plugin instance to `ferrum.config.json`. Newly
discovered plugins receive no permissions by default; applications must grant explicit scopes.
2. Use the host ABI (`__ferrum_abi_invoke` / documented plugin API)—no free host imports.
3. Declare capabilities; exercise a broker round-trip in tests when possible.

### Docs

- User-facing: `docs/<feature>.md`.
- Completeness / competitive honesty: update **[architecture.md](architecture.md)** statuses when major pillars change.
- Keep README feature lists aligned with code (prefer “implemented / partial / future”).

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
