# Ferrumite Developer CLI

The Ferrumite Developer CLI (`ferrumite-cli`) is a cross-platform command-line tool to scaffold new projects, run apps in development mode, build/package bundles, and generate/sign Ed25519 auto-updater keys and manifests.

---

## 1. Installation & Setup

To compile the CLI tool from the workspace root:

```bash
cargo build --package ferrumite-cli --release
# or: make cli-release
```

This places the compiled binary at `target/release/ferrumite-cli` (or run directly via `cargo run -p ferrumite-cli -- <command>`).

---

## 2. Command Reference

### `ferrumite-cli new <project_name>`

Scaffolds a new Ferrumite desktop application inside `<project_name>`.

#### Generated Files:
*   **`Cargo.toml`**: Configures package details and links `ferrum-api` (pointing to the local workspace path when invoked inside the monorepo).
*   **`ferrum.config.json`**: Central JSON configuration declaring window defaults, security policy, shortcuts, and capability permissions.
*   **`src/main.rs`**: Async entry point setting up a `WindowBuilder`, registering a sample `"greet"` handler, and running `App`.
*   **`ui/index.html`**, **`ui/style.css`**, **`ui/app.js`**: Minimal local UI with frameless window controls (`window:drag` / `minimize` / `maximize` / `close`) and `window.ferrum.invoke("greet", ...)`.
*   **`.gitignore`**: Excludes `/target` and `/Cargo.lock`.

---

### `ferrumite-cli dev`

Compiles and launches the desktop application inside the current directory in debug mode.

*   Runs `cargo run` internally and streams compiler/host/webview logs to the terminal.
*   Integrates with frontend dev servers such as Vite (e.g., `bun run dev`) when `build.dev_server` or `FERRUM_DEV_SERVER` is configured, proxying HTTP/WebSocket traffic while injecting `window.ferrum`.

---

### `ferrumite-cli build [--with-plugins]`

Compiles the current desktop application in release mode (`cargo build --release`).

*   Auto-discovers installed `@ferrumite/plugin-*` / `ferrumite-plugin-*` packages in `node_modules` and registers deny-by-default plugin instances in `ferrum.config.json`.
*   With `--with-plugins`, also builds workspace WASM plugins.

---

### `ferrumite-cli bundle [--target <target>] [options]`

Packages the compiled desktop application, `ferrum-helper`, configuration, and UI resources under `target/release/bundle/`.

*   **Platform tool integrations**:
    *   *Linux*: Stages `.tar.gz`, generates `.desktop` / Snap / Flatpak metadata, and runs `appimagetool` for `.AppImage` (verified as a golden-path CI job in `.github/workflows/ci.yml` with `--require-tools`).
    *   *macOS*: Generates `.app` bundles with `Info.plist` / entitlements and supports `--sign`, `--notarize`, `--keychain-profile`, `--sandbox <off|app-store>`, and `--dry-run` (CLI-implemented; not yet gated on live Apple signing certs in CI).
    *   *Windows*: Generates NSIS/MSIX packaging inputs and supports `--cert-pfx`, `--cert-thumbprint`, `--timestamp-url`, `--publisher`, and `--dry-run` (CLI-implemented; not yet gated on live signing certs in CI).

---

### `ferrumite-cli generate-key`

Generates an Ed25519 keypair for signing and verifying `ferrum-updater` update manifests.

---

### `ferrumite-cli sign-update --private-key <b64> --manifest <path>`

Signs an update manifest using canonical Ed25519 signing compatible with `ferrum-updater`'s `ManifestKeyring`.

---

## 3. Best Practices for Developers

1.  **Frameless & Custom Styles**: Set `"decorations": false` and `"transparent": true` under `"window"` in `ferrum.config.json` to build a frameless window styled in CSS.
2.  **Custom Keybindings**: Map key patterns to custom action strings under `"shortcuts"` (e.g., `"Ctrl+Shift+U": "user-custom-action"`) and handle them in JS:
    ```javascript
    window.addEventListener("ferrum-event", (e) => {
        if (e.detail.event === "shortcut-triggered" && e.detail.data.action === "user-custom-action") {
            // Your custom UI logic here
        }
    });
    ```
