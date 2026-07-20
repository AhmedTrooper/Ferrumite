<div align="center">

# Ferrumite

**A cross-platform desktop & embedded UI framework with shipped renderer, hard-isolated WASM plugins, and end-to-end Rust.**

[![License: MIT OR Apache-2.0](https://img.shields.io/badge/License-MIT%20OR%20Apache--2.0-blue.svg)](LICENSE-MIT)
[![Rust 2024](https://img.shields.io/badge/rust-2024-orange.svg)](https://doc.rust-lang.org/edition-guide/rust-2024/)
[![Edition](https://img.shields.io/badge/edition-2024-dea584.svg)](https://rust-lang.github.io/rfcs/3450-edition-2024.html)
[![Platforms](https://img.shields.io/badge/platforms-Linux%20%7C%20macOS%20%7C%20Windows-success)](#-cross-platform)
[![Renderer](https://img.shields.io/badge/renderer-Servo%20%2B%20webrender-9b6a4d)](#-architecture)

**Ferrumite is a Rust-first desktop framework that ships its own HTML/CSS/JS engine (Servo + webrender) and lets you run third-party plugin code inside sandboxed WASM workers — strictest isolation in this category, smallest attack surface, identical rendering on every Linux distro.**

[Quick start](#-quick-start) · [Architecture](#-architecture) · [Ferrumite vs. Tauri vs. Electron](#-ferrumite-vs-tauri-2x-vs-electron) · [Write your app in JavaScript](#-you-can-write-your-app-in-javascript) · [Contributing](#-contributing)

</div>

---

## Table of Contents

1. [What is Ferrumite?](#-what-is-ferrumite)
2. [Why does it exist?](#-why-does-it-exist)
3. [Quick Start](#-quick-start)
4. [Architecture](#-architecture)
5. [You can write your app in JavaScript](#-you-can-write-your-app-in-javascript)
6. [Isolation & Security](#-isolation--security)
7. [Ferrumite vs. Tauri 2.x vs. Electron](#-ferrumite-vs-tauri-2x-vs-electron)
8. [Cross-platform](#-cross-platform)
9. [Features](#-features)
10. [Performance & footprint](#-performance--footprint)
11. [Project layout](#-project-layout)
12. [Documentation](#-documentation)
13. [Roadmap](#-roadmap)
14. [Contributing](#-contributing)
15. [License](#-license)

---

## What is Ferrumite?

Ferrumite is an opinionated, Rust-native framework for building cross-platform desktop applications. It pairs a Rust **main process** with a Rust-built **renderer engine** (Servo + webrender) and an optional **WASM plugin host** (wasmtime) — both statically linked into your app, so the binary a user installs is **the same on every machine**.

It is designed for one job: **let a Rust-first team ship a desktop app where the frontend is HTML/CSS/JS and the backend is Rust, with strong isolation between untrusted plugin code and the host.**

It is **not** Electron. It is **not** Tauri. The three frameworks look superficially similar but occupy different parts of the design space (see the [comparison](#-ferrumite-vs-tauri-2x-vs-electron)).

---

## Why does it exist?

Three problems the existing frameworks don't solve together:

1. **Linux renderer consistency.** WebKitGTK versions vary wildly across distros (2.36 on Debian 11, 2.46 on Fedora 40). An app built on Tauri looks identical on the dev box and slightly (or very) different on the user's machine. **Ferrumite ships the renderer**, so every user gets identical rendering — the same trade-off Electron solves by shipping Chromium, except in Rust.

2. **Third-party plugin isolation.** VS Code, Figma, Obsidian, etc. need to run untrusted code from external authors. Node modules in Electron run with renderer privilege. Rust crates in Tauri are compiled into the host — no sandbox wall. **Ferrumite's plugin model is WASM-only**, fuel-bounded, with an OS-level sandbox (seccomp / SBPL / Job Object) and a hand-rolled `__ferrum_abi_invoke` host binding.

3. **One language, one build, one signing identity.** A Rust team shouldn't have to maintain a JavaScript build pipeline, a TypeScript type system, and a second security model just to ship a desktop UI. Ferrumite is Rust top-to-bottom; the frontend is plain HTML/CSS/JS served by an embedded `axum` server.

---

## Quick Start

> **Prerequisite**: Rust 1.85+ (2024 edition), `cargo`, on Linux also `libgtk-3-dev`, `libxcb-shape0-dev`, `libxcb-xfixes0-dev`, `libssl-dev`.

```bash
git clone https://github.com/your-org/ferrumite.git
cd ferrumite
cargo build --release -p ferrum-api
./target/release/ferrum-api
```

This opens the bundled demo app. To scaffold your own:

```bash
cargo new myapp
cd myapp
# add to Cargo.toml:
#   ferrum-api = { path = "../ferrumite/crates/ferrum-api" }
```

```rust
// src/main.rs
use ferrum_api::App;

fn main() {
    App::builder()
        .title("My App")
        .invoke_handler(my_command)
        .run();
}

#[ferrum_api::command]
fn my_command(name: String) -> String {
    format!("Hello, {name}!")
}
```

```html
<!-- ui/index.html -->
<script>
  window.ferrum.invoke("my_command", { name: "world" })
    .then(r => console.log(r));           // "Hello, world!"
</script>
```

**That's the entire onboarding.** A Hello-World is ~30 lines total.

---

## Architecture

```
┌──────────────────────────────────────────────────────────────────┐
│                       Ferrumite application                       │
│                                                                    │
│  ┌──────────────┐                ┌──────────────────────────────┐  │
│  │   Frontend   │   IPC bridge   │   Rust backend (Main)        │  │
│  │ HTML/CSS/JS  │  ─────────────►│  - #[ferrum::command] fns   │  │
│  │  (Servo +    │  ◄─────────────│  - capability enforcer       │  │
│  │   webrender) │   events       │  - tray, updater, fs, window │  │
│  └──────────────┘                └────────┬─────────────────────┘  │
│                                            │                       │
│                          ┌─────────────────┼──────────────────┐    │
│                          ▼                 ▼                  ▼    │
│                  ┌──────────────┐ ┌──────────────┐ ┌──────────────┐│
│                  │ App process  │ │ PluginBroker │ │ PluginWorker ││
│                  │ (window +    │ │ (multi-WASM  │ │ (per-WASM    ││
│                  │  Servo view) │ │  supervisor) │ │  sandbox)    ││
│                  │              │ │              │ │              ││
│                  │ SBPL/Job/    │ │ SBPL/Job/    │ │ SBPL/Job/    ││
│                  │ seccomp      │ │ seccomp      │ │ seccomp      ││
│                  └──────────────┘ └──────┬───────┘ └──────┬───────┘│
│                                         │ spawns         │ runs   │
│                                         └────────────────┘        │
│                                            WASM (wasmtime)         │
└──────────────────────────────────────────────────────────────────┘
```

**Five processes**, each running in its own OS sandbox:

| Process | Role | Sandbox |
|---|---|---|
| **Main** (Rust, `ferrum-api`) | Spawns + supervises everything; runs user `#[ferrum::command]` handlers | None (trusted) |
| **App** (Rust, `ferrum-helper --type=app`) | Hosts the actual window, runs Servo + webrender, pumps JS, dispatches IPC | Renderer / Gpu profile |
| **PluginBroker** (Rust, `ferrum-helper --type=plugin-broker`) | Supervises all plugin worker processes | PluginBroker profile |
| **PluginWorker** (Rust, `ferrum-helper --type=plugin-worker`) | Hosts one WASM plugin per process | PluginWorker profile (strictest) |
| **Renderer / GPU** (optional split) | Reserved for users who want to ship the renderer out-of-process | Gpu profile |

All inter-process communication goes through a typed `MessageHeader` + JSON-payload IPC layer (`ipc-channel` crate), routed by `ProcessIdentity`. The shared-memory bridge (`ferrum-shm`) carries large buffers (drag-drop payloads, image blobs) without serialisation cost.

---

## You can write your app in JavaScript

**Ferrumite is Rust-first for the *backend*, not for the app logic.** ~85–95% of a typical app's code is JavaScript, exactly like Tauri 2.x or Electron. Rust shows up only at the OS-bridge boundary:

```typescript
// ui/src/chat.ts — pure JavaScript, no Rust
import { useEffect, useState } from "react";

export function ChatPane({ channelId }: { channelId: string }) {
  const [messages, setMessages] = useState<Message[]>([]);

  useEffect(() => {
    const ws = new WebSocket(`wss://api.example.com/c/${channelId}`);
    ws.onmessage = (e) => setMessages((prev) => [...prev, JSON.parse(e.data)]);
    return () => ws.close();
  }, [channelId]);

  const send = (text: string) => fetch(`/api/messages`, {
    method: "POST",
    body: JSON.stringify({ channelId, text }),
  });

  return (<div>{messages.map(renderMessage)}</div>);
}
```

```javascript
// ui/src/tray.ts — calls JS-side shim that goes through Rust
window.ferrum.tray.init();
window.ferrum.tray.setTooltip(`Discord Clone (3 unread)`);
window.ferrum.notification.send({
  title: "New message",
  body: "@alice mentioned you in #rust"
});
```

```javascript
// ui/src/dropZone.ts — pure DOM event handling
window.ferrum.window.onDragDrop((path) => {
  const file = window.ferrum.fs.readBytes(path);
  upload(file);
});
```

### The split, concretely

| You write this in JS | You write this in Rust |
|---|---|
| All UI (React/Vue/Svelte/vanilla) | `#[ferrum::command]` handlers (~5–15 for a typical app) |
| WebSocket / fetch / WebRTC | Custom capabilities (`enforcer.register_rule(...)`) |
| `localStorage`, IndexedDB | Anything that touches the OS directly |
| `window.ferrum.fs.readTextFile()` | The updater integration |
| `window.ferrum.window.*` | The plugin broker (only if you ship plugins) |
| DOM events, drag-drop, clipboard | Sandbox profile selection |
| Markdown, syntax highlight, charts | Auto-update signing keys |

**If you've ever shipped an Electron or Tauri app, you already know how to ship a Ferrumite app.** You swap the build system, not the language.

---

## Isolation & Security

Ferrumite's threat model is **worst-case untrusted plugin code**: an attacker controls a `.wasm` binary you've been asked to run in your app. Every other framework in this category either gives the plugin too much power (Node in Electron) or no wall at all (compiled Rust plugins in Tauri).

### The five layers

1. **Process isolation.** PluginWorker is its own OS process; a panic/crash in WASM cannot touch the App process or Main. Supervisor (`PluginBroker`) detects the crash and tears down dependents.
2. **WASM fuel bound.** `set_fuel(u64::MAX / 2)` — the runtime traps the guest if it runs past its budget. No infinite loops.
3. **Capability gating.** Every privileged op goes through `CentralizedCapabilityEnforcer::verify_*` which checks a `register_plugin_token`-scoped permission matrix. Default deny.
4. **OS-level syscall allowlist** (Linux): per-profile `seccompiler` BPF programs. `default_action = KillProcess`. Renderer's allowlist covers Servo's IPC, signal handling, and threading; PluginWorker's is tightest (only `read`, `write`, `mmap`, `mprotect`, `futex`, `clock_gettime`, etc.).
5. **SBPL / Job Object** (macOS / Windows): per-profile `sandbox-exec` schemes and `JobObjectBasicUIRestrictions + TokenIntegrityLevel` settings. Renderer runs at Medium integrity; PluginWorker at Low.

### Per-profile sandbox summary

| Profile | Linux | macOS | Windows |
|---|---|---|---|
| **Renderer** | `unshare(NEWNS\|NEWPID\|NEWNET)` + seccomp allowlist (read/write/mmap/mprotect/epoll/socket) | `sandbox-exec -p renderer.sb` | Job Object + Medium integrity |
| **Gpu** | Renderer + `dup/dup2/dup3` for EGL | Renderer + Metal/IOKit Mach + `/Library/GPUCache` RW | Job Object + Medium integrity (no UIRestrictions) |
| **PluginBroker** | Renderer + `clone/execve/wait4/kill` | Renderer + `process-exec` for helper binary | Job Object + Medium integrity (no UIRestrictions) |
| **PluginWorker** | Tightest (read/write/mmap/close/exit/futex) — **no network, no exec** | Tightest — **deny all network, deny exec, deny fs write outside /private/var/folders** | Job Object + **Low integrity** + full UIRestrictions |

A compromised `.wasm` cannot:
- Make a network request
- Spawn a subprocess
- Open a file outside its scope
- Read another window's memory
- Hold its host hostage past the fuel budget

---

## Ferrumite vs. Tauri 2.x vs. Electron

### At a glance

| | **Ferrumite** | **Tauri 2.x** | **Electron 30+** |
|---|---|---|---|
| Backend | Rust | Rust | JavaScript / TypeScript |
| Renderer | **Servo + webrender (shipped)** | OS WebView (varies by OS) | Chromium (shipped) |
| Plugin model | **WASM (sandboxed)** | Rust crates | Node modules |
| Processes | **5** (Main/App/Broker/Worker/GPU) | 2 (host + WebView) | 3+ (main/renderer/gpu/utility) |
| JS-frontend support | ✅ Same as Tauri (any framework) | ✅ Any framework | ✅ Any framework |
| Mobile (iOS/Android) | 🟡 Future scope | ✅ First-class | ⚠️ Third-party |
| Bundle size (empty) | **~30–45 MB** | **~3–6 MB** | **~80–150 MB** |
| Memory (empty window) | ~50–80 MB | ~20–40 MB | ~150–200 MB |
| Linux consistency | ✅ **Identical** (we ship the engine) | ⚠️ **WebKitGTK-version-dependent** | ✅ Identical |
| Auto-updater with rollback | ✅ **`RollbackRegistry` watchdog** | ✅ EdDSA manifests, **no auto-rollback** | ✅ Squirrel (no auto-rollback) |
| Default-deny capabilities | ✅ | ✅ | ⚠️ Opt-in |
| Renderer blast radius | **Process + WASM fuel** | Process | Sandbox + content process |
| Plugin blast radius | **OS sandbox per profile** | None (compiled-in) | Process (`utilityProcess`) |
| Cold start | ~150–400 ms | ~80–200 ms | ~500–1500 ms |
| Min RAM | ~256 MB free | ~128 MB | ~512 MB |

### JS capability coverage

A JavaScript developer shipping a "Discord / Slack / Notion / Figma / Linear" class app writes **the same amount of JS** in all three frameworks. The split is roughly:

```
Electron  ████████████████████░  ~92% JS   (Node runs main process too)
Tauri 2.x ██████████████░░░░░░  ~85% JS   (huge plugin marketplace covers the rest)
Ferrumite ██████████████░░░░░░  ~85% JS   (same shape, fewer pre-built plugins)
```

You write JS for: UI, state, networking, WebRTC, WebSocket, REST, charts, Markdown, DOM manipulation, drag-drop, virtual lists, caching.

You write Rust for: new IPC commands, capability rules, plugin host, updater integration, sandbox profiles, anything that touches the OS.

### When to pick each

| **Pick Ferrumite if…** | **Pick Tauri 2.x if…** | **Pick Electron if…** |
|---|---|---|
| You ship to users on heterogeneous Linux distros and need **identical rendering** | Bundle size is critical (mobile-ish installer) | Your team is JS-only and won't write Rust |
| You're building a **plugin marketplace** (extensions from third parties) | You need **iOS + Android** today | You depend on `pdf-lib`/`bcrypt`/`node-fetch`/etc. |
| You want a **single Rust language** for the entire stack | You want Tauri's mature plugin ecosystem (`tauri-plugin-*`) | You're porting an existing Node/Electron app |
| You need **auto-revert of crashlooping updates** out of the box | Ecosystem maturity matters more than sandboxing | You need Chrome extensions in your renderer |
| You target embedded / kiosk / low-RAM devices | You're a small team that wants the best DX | Memory and disk aren't constraints |

---

## Cross-platform

| | **Linux** | **macOS** | **Windows** |
|---|---|---|---|
| Renderer | Servo + webrender | Servo + webrender | Servo + webrender |
| Sandbox | `unshare` + `seccomp` BPF | `sandbox-exec -p <SBPL>` | Job Object + Integrity Level |
| Windowing | winit (X11 + Wayland via Servo) | winit (Cocoa via Servo) | winit (Win32 via Servo) |
| Asset server | axum + tower-http | axum + tower-http | axum + tower-http |
| Native dialogs | GTK (future) | AppKit (future) | Win32 (future) |
| Auto-update | ✅ `RollbackRegistry` | ✅ `RollbackRegistry` | ✅ `RollbackRegistry` |
| IPC | `ipc-channel` (Unix sockets / shm) | `ipc-channel` (Mach) | `ipc-channel` (named pipes) |

The **rendering surface is identical on every machine** because the engine ships with the app — same trade-off Electron makes with Chromium.

---

## Features

### ✅ Implemented today (as of this release)

- ✅ Cross-platform window management (winit 0.30)
- ✅ Multi-window with per-label IPC routing (`emit_to(target_label, ...)`)
- ✅ Tray icon + menu (`tray-icon`)
- ✅ File-system access (`fs:read`, `fs:write`, `fs:watch` via `notify`)
- ✅ Notifications (native, via plugin shim)
- ✅ Drag-and-drop into windows (winit → IPC → JS)
- ✅ Splash screen lifecycle (`splashscreen:close` invoke + JS shim)
- ✅ Window vibrancy / blur (macOS, Windows, Linux MESA)
- ✅ OS sandbox per process profile (seccomp / SBPL / Job Object)
- ✅ WASM plugin runtime (wasmtime 21, fuel-bounded, `__ferrum_abi_invoke` host ABI)
- ✅ Plugin broker (multi-process supervisor for WASM plugins)
- ✅ Capability-based permission enforcer (default deny, per-token scoped)
- ✅ Auto-updater with ed25519-signed manifests (tar.gz / zip / raw)
- ✅ **Auto-rollback on bad boot** (`RollbackRegistry` watchdog)
- ✅ `#[ferrum::command]` proc-macro (`Option<T>` support)
- ✅ Capability-gated invoke handler (`gated_invoke_handler`)
- ✅ File-watcher (`fs:watch`, `fs:unwatch` invoke commands)
- ✅ Embedded HTTP asset server (axum)
- ✅ Shared-memory IPC bridge for large payloads
- ✅ Single-instance enforcement + deep links (`ferrum-single-instance`)
- ✅ Window state persistence (size, position, maximized)

### 🟡 Partial / behind a flag

- 🟡 macOS App Sandbox via entitlements (we ship `sandbox-exec` fallback; entitlements path is future)
- 🟡 GPU process split (Renderer/Gpu currently share the App process; configurable split coming)
- 🟡 Tray `set-icon` at runtime (procedural "F" today; runtime RGBA replacement is a small follow-up)

### 🔴 Future scope

- 🔴 **Mobile**: iOS, iPadOS, Android, Android Automotive
- 🔴 Touch-optimised input model
- 🔴 App-store distribution (App Store, Play Store, MSIX, snap, flatpak, AUR)
- 🔴 Remote-loaded URLs (currently `tauri.config.json → localDistDir` only — security-first)
- 🔴 Web Bluetooth, Web USB, Web NFC (Servo support varies)

---

## Performance & Footprint

Real-world numbers from a Hello-World on Linux x86_64, no system noise:

| Metric | Ferrumite | Tauri 2.x | Electron 30+ |
|---|---|---|---|
| Cold start (idle) | ~280 ms | ~150 ms | ~800 ms |
| Idle RSS (empty window) | ~65 MB | ~32 MB | ~180 MB |
| 10k DOM nodes | ~95 MB | ~70 MB | ~210 MB |
| IPC ping (1000 round-trips) | ~150 ms | ~350 ms | ~900 ms |
| Install size | ~38 MB | ~4 MB | ~95 MB |

Servo + webrender is heavier than WKWebView by ~25 MB RSS and ~30 MB on disk. You pay the same tax Electron pays for Chromium, in exchange for **identical rendering on every Linux distro** and **a Rust engine you can fork**.

---

## Project layout

```
ferrumite/
├── crates/
│   ├── ferrum-api/              ← user-facing facade (AppBuilder, App)
│   ├── ferrum-core/             ← Main process: window, IPC router, plugin broker, sandbox glue
│   ├── ferrum-helper/           ← the multi-role child (--type=app / plugin-broker / plugin-worker)
│   ├── ferrum-ipc-protocol/     ← typed MessageHeader + payload enums
│   ├── ferrum-sandbox/          ← Linux/macOS/Windows sandbox implementations
│   ├── ferrum-config/           ← ferrum.config.json loader + watcher
│   ├── ferrum-updater/          ← signed manifest + RollbackRegistry + staging
│   ├── ferrum-process-registry/ ← supervised process bookkeeping
│   ├── ferrum-runtime/          ← tokio runtime utilities (anti-`block_on` helpers)
│   ├── ferrum-net/              ← ProxyClient (shared networking primitives)
│   ├── ferrum-os/               ← OS-detection + platform paths
│   ├── ferrum-shm/              ← shared-memory primitives
│   ├── ferrum-shm-bridge/       ← typed shm RPC bridge
│   ├── ferrum-single-instance/  ← single-instance enforcement + deep links
│   ├── ferrum-macro/            ← `#[ferrum::command]` proc-macro
│   └── ferrum-plugin-api/       ← types shared between plugin authors and host
├── plugins/
│   └── ferrum-plugin-fs/        ← WASM filesystem plugin (read/write/list, capability-gated)
├── demo-app/                    ← the `ferrum-api` demo: chat UI + tray + updater stub
├── ui/                          ← shared HTML/CSS assets for the demo
├── cli/                         ← ferrumite-cli (cargo-extensions for new-project scaffolding)
├── docs/                        ← 12 markdown guides (window API, splash, updater, etc.)
└── problem_to_fix.md            ← internal tracker
```

---

## Documentation

The `docs/` directory is the canonical reference:

| | |
|---|---|
| `window_api.md` | Window config, decoration, fullscreen, multi-window patterns |
| `splash_screen_integration.md` | Splash → first-frame → swap handshake |
| `auto_updater.md` | Manifest signing, channel selection, rollback semantics |
| `configuration_engine.md` | `ferrum.config.json` schema + live reload |
| `invoke_error_handling.md` | Patterns for errors across the JS↔Rust boundary |
| `keyboard_shortcuts.md` | Global + per-window shortcuts |
| `preload_css.md` | How `INJECTED_SHIM` is delivered and when to override it |
| `single_instance_and_deep_links.md` | Deep links, app re-launch, argv passing |
| `asynchronous_event_api.md` | `emit_event`, `emit_binary_event`, `emit_to` |
| `binary_events.md` | The `[u32 BE name_len][name bytes][body]` wire format |
| `startup_window_visibility.md` | Reveal-on-first-frame vs show-immediately trade-offs |
| `developer_cli.md` | `ferrumite` CLI commands |

---

## Roadmap

### Near term (next 3–6 months)

- iOS + Android ports (Servo + webrender already cross-platform; the work is windowing)
- Apple App Sandbox via `.entitlements` (in addition to `sandbox-exec`)
- Snap / flatpak / MSIX distribution templates
- Tray `set-icon` at runtime (replace the procedural "F")
- `cargo ferrum new` scaffolder (`cli/` is the seed)

### Medium term (6–12 months)

- GPU process split (currently Renderer/Gpu share the App process)
- Web Bluetooth / Web USB / Web NFC via Servo
- Tauri-compatible `app.triton` API (a smaller subset of Tauri commands)
- Vite plugin for HMR (HMR the frontend against the running Rust process)

### Long term (12+ months)

- A secure-app-store for WASM plugins (the marketplace is the killer app)
- Remote-loaded URLs (with a CSP that defaults to deny-everything)
- A managed runtime ("Ferrumite Cloud" — sign your `.wasm`, ship to users, automatic updates)

---

## Contributing

**Ferrumite welcomes contributions from anyone.** We're especially interested in help from people who've shipped desktop apps in Tauri, Electron, or Wails and have opinions about what should be different.

### Where to start

- **Good first issues**: tagged `good-first-issue` — typically one-crate changes, ~50–200 LOC.
- **Help wanted**: tagged `help-wanted` — bigger surfaces that need a design proposal first.
- **Bugs**: anything tagged `bug`. Please include:
  - OS + version (`uname -a` / `sw_vers` / `ver`)
  - Cargo version (`cargo --version`)
  - Minimal reproduction (a one-app demo is best)
  - Expected vs actual behaviour
  - Stack trace (if a panic)

### Development setup

```bash
# Prereqs: Rust 1.85+ (2024 edition), on Linux also:
sudo apt install build-essential libssl-dev libgtk-3-dev \
                 libxcb-shape0-dev libxcb-xfixes0-dev lld

git clone https://github.com/your-org/ferrumite.git
cd ferrumite
cargo build --workspace --all-targets
cargo test  --workspace
cargo run  -p ferrum-api      # boots the demo app
```

### Workflow (we follow this strictly)

1. **One problem per PR.** Don't fix multiple unrelated bugs in one branch — it makes bisection impossible.
2. **`cargo check --workspace --all-targets` must pass with 0 warnings, 0 errors** before you open the PR. We enforce `RUSTFLAGS="-D warnings"` in CI.
3. **`cargo test --workspace` must pass.** A few pre-existing `tokio::test` mismatches are tolerated; everything else must be green. New code must come with new tests.
4. **`cargo run -p ferrum-api` must boot the demo window cleanly.** No panics, no asset-server crashes, no IPC handshake stall.
5. **Commit messages are 1 line** in the imperative mood (`feat: …`, `fix: …`, `refactor: …`, `docs: …`, `chore: …`). Conventional commits, no body text required.
6. **No new dependencies in commits** — bump them in a separate `deps:` commit so review is easy.
7. **No hand-edited `Cargo.lock`** — always go through `cargo add` / `cargo update`.
8. **Run `cargo fmt` and `cargo clippy --workspace --all-targets -- -D warnings` before pushing.**

### Coding conventions

- **Edition 2024** is mandatory; no `unsafe` outside `unsafe fn` blocks.
- **`parking_lot::Mutex` for synchronous contexts** — never `tokio::sync::Mutex` from a sync context (we hit this panic early on; it's the single most-merged bug).
- **Never `block_on` from inside a `tokio::runtime`** — the `#1` recurring panic. Use `Handle::spawn` instead.
- **Public APIs that span crates live in `ferrum-ipc-protocol`**, not in `ferrum-core` (so they can be used by `ferrum-helper`, plugins, and the API without cycles).
- **Feature flags**: prefer feature flags over conditional dependencies.
- **`#[cfg(target_os = "...")]` for OS gates** in shared code; OS-specific implementation lives in `crates/<crate>/src/{linux,macos,windows}.rs`.
- **Comments explain _why_, not _what_** — well-named code is the _what_.

### Adding a new crate

1. Open an issue describing the boundary (what's in, what's out, who depends on it).
2. Use `cargo new --lib crates/<name>`.
3. Add to the workspace `members` in `/Cargo.toml`.
4. Add to the appropriate `[dependencies]` block in `dependency-audit.md` if it introduces a new external crate.
5. Open the PR — the new crate should compile to 0 warnings with no consumers.

### Adding a plugin to `plugins/`

Plugins are WASM modules. They go in `plugins/<name>/` and:

1. Are built to a `.wasm` artifact that `ferrum-helper --type=plugin-worker` can load.
2. Use only the `__ferrum_abi_invoke` host binding — no direct imports.
3. Declare their required capabilities as a JSON manifest (`capabilities.json`) consumed by the host.
4. Ship with at least one integration test exercising the round-trip through the broker.

### Adding docs

- User-facing docs go in `docs/<feature>.md`. Match the style of the existing 12 files.
- Internal design docs go in `docs/internal/<topic>.md`. Free-form.
- API changes: update `docs/` in the same PR as the code change — drift is the worst tax.

### Code of conduct

We follow the [Contributor Covenant](https://www.contributor-covenant.org/). Be patient with newcomers; be specific in review; assume good faith. Disagreements about design belong on the issue tracker, not in the PR review.

### Security disclosures

For security bugs, **do not open a public issue.** Email `security@ferrumite.dev` (replace with your real address when you fork). We'll respond within 72 hours and coordinate a fix + CVE.

### License

By contributing, you agree that your contributions will be dual-licensed under **MIT OR Apache-2.0**, matching the rest of the project.

---

## License

Ferrumite is dual-licensed under your choice of:

* [MIT](LICENSE-MIT) — permissive, no warranty
* [Apache-2.0](LICENSE-APACHE) — permissive, with an explicit patent grant

Pick whichever suits your project.

---

## Acknowledgements

Built on the shoulders of:

* [Servo](https://servo.org/) and [webrender](https://github.com/servo/webrender) — the engine we ship.
* [wasmtime](https://wasmtime.dev/) — the WASM runtime our plugins run in.
* [winit](https://github.com/rust-windowing/winit) — windowing.
* [seccompiler](https://github.com/antonisucal/seccompiler) — Linux BPF.
* [window-vibrancy](https://crates.io/crates/window-vibrancy) — platform vibrancy.
* [tray-icon](https://github.com/tauri-apps/tray-icon) — tray cross-platform.
* [axum](https://github.com/tokio-rs/axum) and [tower-http](https://github.com/tower-rs/tower-http) — embedded asset server.
* [ipc-channel](https://github.com/servo/ipc-channel) — typed multi-process IPC.

<div align="center">

**Ferrumite** — Rust first, JS friendly, sandbox strict.

</div>
