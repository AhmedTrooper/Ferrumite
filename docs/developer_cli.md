# Ferrumite Developer CLI

The Ferrumite Developer CLI (`ferrumite-cli`) is a lightweight, cross-platform command-line utility designed to scaffold new projects, run apps in development mode with active hot-reloading configurations, and compile highly optimized production bundles.

---

## 1. Installation & Setup

To compile the CLI tool from the workspace root:

```bash
cargo build --package ferrumite-cli --release
```

This places the compiled binary in `target/release/ferrumite`. You can copy this binary to your path or reference it directly.

---

## 2. Command Reference

### `ferrumite new <project_name>`

Scaffolds a new, fully configured Ferrumite desktop application inside a directory named `<project_name>`.

#### Generated Files:
*   **`Cargo.toml`**: Configures package details and links `ferrum-api`. If executed inside our local development workspace, it dynamically configures a local `path` dependency so you can compile and run instantly without publishing to a registry.
*   **`ferrum.config.json`**: Central JSON configuration declaring window dimensions, hidden startup state, keybindings (F5/Ctrl+R reloads), and filesystem capability permissions.
*   **`src/main.rs`**: A standard async main entry point setting up a `winit` window, registering a sample `"greet"` backend invoke handler, and running the `App` orchestrator.
*   **`ui/index.html`**: Minimal local page with a custom frameless titlebar (`window:drag` / `window:minimize` / `window:maximize` / `window:close`) and a `greet` form wired through `window.ferrum.invoke`.
*   **`ui/style.css`**: Local stylesheet, no remote fonts.
*   **`ui/app.js`**: Frontend IPC bridge; all listeners wired via `addEventListener`, no inline handlers (CSP `default-src 'self'`).
*   **`.gitignore`**: Excludes build artifacts and local lockfiles (`/target`, `/Cargo.lock`).

---

### `ferrumite dev`

Compiles and launches the desktop application inside the current directory in debug mode.

*   Runs `cargo run` internally.
*   Seamlessly integrates with frontend bundlers like Vite (e.g., `npm run dev`), proxying the dev server and HMR WebSockets, and automatically injecting the `window.ferrum` bridge securely into the stream.
*   Streams all compiler outputs, startup diagnostics, console messages (`println!`), and webview logs directly back to your active terminal.
*   Works in tandem with configuration dynamic hot-reloading (F5 / Ctrl+R refreshes layout properties and keybindings instantly from disk).

---

### `ferrumite build`

Compiles the current desktop application with full release optimization.

*   Runs `cargo build --release` internally.
*   Saves the compiled binary inside `target/release/`.

---

### `ferrumite bundle [--target <target>]`

Packages the compiled desktop application, helper process, configuration, and UI resources into standalone release installers and release archives under `target/release/bundle/`.

*   **Targets supported**: `linux-appimage`, `macos-dmg`, `windows-nsis`, `tar.gz`, `zip`.
*   **Staged output structure**: Co-locates `bin/`, `ui/`, and `ferrum.config.json` into a single release package suitable for direct execution or auto-updater deployment.
*   **Platform tool integrations**:
    *   *Linux*: Generates `.desktop` files and integrates with `appimagetool` when available in PATH.
    *   *macOS*: Creates structured `.app` bundles with `Info.plist` and automatically invokes `codesign` if `CODESIGN_IDENTITY` is set in the environment.
    *   *Windows*: Generates NSIS installer scripts (`installer.nsi`) and invokes `makensis` when available.

---

## 3. Best Practices for Developers

1.  **Frameless & Custom Styles**: You can set `"decorations": false` and `"transparent": true` under `"window"` in `ferrum.config.json` to configure a frameless, transparent interface, then style it using modern CSS.
2.  **Custom Keybindings**: Map key patterns to arbitrary action strings inside `"shortcuts"` (e.g., `"Ctrl+Shift+U": "user-custom-action"`), then subscribe to these events inside your guest application:
    ```javascript
    window.addEventListener("ferrum-event", (e) => {
        if (e.detail.event === "shortcut-triggered" && e.detail.data.action === "user-custom-action") {
            // Your custom UI logic here
        }
    });
    ```

