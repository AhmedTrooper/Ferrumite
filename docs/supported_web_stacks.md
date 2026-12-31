# Supported Web Stacks (Servo Matrix)

Ferrumite uses Servo as its embedded rendering engine. This provides consistent cross-platform rendering, but it means that **not all web features (especially those designed for Chromium/V8) are supported.**

This document defines the **official support matrix** for UI stacks in Ferrumite. Failures outside of this matrix are considered engine limitations (Servo), not Ferrumite framework gaps.

## Supported Stacks

1. **Vanilla HTML/CSS/JS (ES Modules)** — *verified in-tree*
   - Standard DOM manipulation
   - `fetch` API (same-origin and capability-gated host fetch)
   - CSS Grid and Flexbox (core features)
   - ES6 modules (`<script type="module">`)

2. **Vite + React / Vite + Vue 3 (built bundles & dev server)** — *supported via `build.serve_dir` / `build.dev_server`, subject to Servo compatibility*
   - Production static builds (`vite build` → `dist/`) can be served through `build.serve_dir` over `ferrum://` or HTTP.
   - Vite dev servers can be wired via `build.dev_server` (or `ferrumite-cli dev`), which proxies HTTP/WebSocket traffic while injecting `window.ferrum`.
   - Note: no Vite+React or Vite+Vue example is currently checked into `examples/`; validate your specific UI dependency tree on Servo before shipping.

## Native Bundle Asset Protocol

Production bundles default to loading local HTML, CSS, JavaScript, images, and other static files directly through Servo without opening a localhost HTTP listener:

```json
{
  "build": {
    "serve_dir": "dist/",
    "asset_protocol": "ferrum"
  }
}
```

In this default production mode (`"asset_protocol": "ferrum"`), window paths such as `dist/index.html` resolve to `ferrum://app/index.html`. Ferrumite registers the scheme through Servo's native protocol registry, serves MIME-typed responses from the canonical `serve_dir`, and rejects path traversal outside that directory. Setting `"asset_protocol": "http"` or configuring `build.dev_server` switches to HTTP/WebSocket transport (so Vite HMR continues to work in development).

## Known Unsupported or Broken APIs (Engine Limitations)

Because Servo is actively developing its web platform support, certain APIs common in Electron/Chromium apps are currently **unsupported** or **partially broken**:

- **WebRTC / Media Capture**: `navigator.mediaDevices.getUserMedia`, peer connections, and advanced audio/video streaming are not currently supported.
- **Advanced WebGL / WebGPU**: While WebGL exists, complex 3D scenes or bleeding-edge WebGL2/WebGPU features may fail or underperform.
- **Service Workers**: Full PWA offline caching via Service Workers is not guaranteed.
- **Complex CSS Houdini / Container Queries**: Bleeding-edge CSS features may gracefully degrade or break layout.
- **Web Bluetooth / WebUSB / WebSerial**: Hardware access APIs are not supported via the web engine (use Rust host plugins instead).

## Reporting UI Bugs

When you encounter a UI bug:
1. Verify if the bug reproduces in a standard Servo nightly build.
2. If it is a Servo bug, file it upstream at [servo/servo](https://github.com/servo/servo).
3. If it only happens inside Ferrumite (e.g., IPC bridging, host capabilities, windowing), file it in the Ferrumite issue tracker.

Marketing Ferrumite as supporting "any web framework" is an aspiration. Validate your UI stack on Servo early.

## Verification (P-33: executable truth)

In-tree runnable examples and test suites:

- `cargo run -p minimal --release` — vanilla HTML/CSS/JS smoke app (`examples/minimal/ui/`, single window, `window.ferrum.invoke`)
- `cargo run -p capability-demo --release` — vanilla HTML/CSS/JS multi-window app (`examples/capability-demo/ui/`, `window:create`/`window:close` + capability-gated `demo:fs-read` and `demo:updater-check` handlers)
- `cargo test -p ferrum-core --lib` — enforcer, `security_policy`, `ferrum://` traversal guard, `invoke_transport`, and `ssrf_guard` unit tests
- `make precommit` — runs `make test-js` (`bun run build` in `packages/api` + `packages/test`, `test_drift.js`, `test_shim_isolation.js`, `ferrum-bridge-manifest`), `cargo test --workspace`, `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`, and `tsc --noEmit`
