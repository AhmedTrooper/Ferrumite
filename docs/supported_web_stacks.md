# Supported Web Stacks (Servo Matrix)

Ferrumite uses Servo as its embedded rendering engine. This provides consistent cross-platform rendering, but it means that **not all web features (especially those designed for Chromium/V8) are supported.**

This document defines the **official support matrix** for UI stacks in Ferrumite. Failures outside of this matrix are considered engine limitations (Servo), not Ferrumite framework gaps.

## Verified Supported Stacks

The following web technologies are tested and officially supported for building Ferrumite frontends:

1. **Vanilla HTML/CSS/JS (ES Modules)**
   - Standard DOM manipulation
   - `fetch` API (same-origin and capability-gated host fetch)
   - CSS Grid and Flexbox (core features)
   - ES6 modules (`<script type="module">`)

2. **Vite + React (Vanilla JS/TS build)**
   - Production builds (`vite build`) are supported.
   - Core React (v18+) rendering and hooks.
   - Vite HMR is fully supported in development mode via `ferrumite dev`, which automatically proxies HMR WebSockets and injects the necessary IPC bridge.

3. **Vite + Vue 3**
   - Production builds (`vite build`) are supported.
   - Core Vue 3 reactivity and components.

## Native Bundle Asset Protocol

Production bundles can load local HTML, CSS, JavaScript, images, and other static files directly through Servo without opening a localhost HTTP listener:

```json
{
  "build": {
    "serve_dir": "dist/",
    "asset_protocol": "ferrum"
  }
}
```

With this opt-in mode, window paths such as `dist/index.html` resolve to `ferrum://app/index.html`. Ferrumite registers the scheme through Servo's native protocol registry, serves MIME-typed responses from the canonical `serve_dir`, and rejects path traversal outside that directory. A configured development server still takes precedence so Vite HMR continues to use HTTP/WebSocket transport.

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

Marketing Ferrumite as supporting "any web framework" is an aspiration. Today, stick to the matrix above for production guarantees.

## Verification (P-33: executable truth)

Every stack above is proven by a runnable artifact:

- `cargo run -p minimal --release` — vanilla HTML/CSS/JS smoke (single window, `window.ferrum.invoke`)
- `examples/capability-demo` — Vite React production build (`vite build` → `dist/`) with `window:create`/`window:close` + capability-gated `fs:read`
- `cargo test -p ferrum-core --lib` — 16 enforcer + security_policy + SSRF guard tests (matrix boundaries)
- `cargo test --workspace --all-features` — 142 tests (1 drift test requires `npm run build` in `packages/api` for `dist/index.js`)
