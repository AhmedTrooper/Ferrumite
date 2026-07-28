# Ferrumite Install Layout

Ferrumite is a dual-binary framework. A fully packaged application consists of the main application executable and the `ferrum-helper` binary.

To ensure correct execution across different environments, Ferrumite locates the `ferrum-helper` binary using the following priority order:

1. **Explicit Configuration:** If `AppBuilder::helper_binary_path(path)` was called, this explicit path is used.
2. **Next to the Main Executable:** The standard production layout where `ferrum-helper` (or `ferrum-helper.exe` on Windows) is placed in the exact same directory as the main executable.
3. **`bin/` Subdirectory:** Often used in Linux/macOS standard packaging (like AppImage, or FHS structures). Ferrumite checks `<executable_dir>/bin/ferrum-helper`.
4. **macOS Frameworks Directory:** In a macOS `.app` bundle, if the main executable is in `Contents/MacOS`, the framework will also check `Contents/Frameworks/ferrum-helper`.
5. **Development Layout (`cargo run`):** When launched via `cargo run`, the `CARGO_MANIFEST_DIR` environment variable is present. The framework falls back to locating (and optionally compiling) the helper in the `target/debug/` or `target/release/` directories at the workspace root.

## Linux Golden Path (P-09)

For a runnable Linux artifact, the **golden path** is:

```bash
# 1. Build the app in release mode.
cargo build --release -p minimal

# 2. Install appimagetool (one-time per host). It's not in apt;
#    pull the continuous build straight from GitHub:
sudo curl -L \
  https://github.com/AppImageCommunity/AppImageKit/releases/download/continuous/appimagetool-x86_64.AppImage \
  -o /usr/local/bin/appimagetool
sudo chmod +x /usr/local/bin/appimagetool

# 3. Bundle the AppImage + tar.gz.
cd examples/minimal
ferrumite bundle \
  --target linux-appimage \
  --require-tools
```

After step 3 you'll have:

```
examples/minimal/target/release/bundle/
├── minimal-0.1.0-x86_64.AppImage   ← single-file artifact, chmod +x to run
└── minimal-0.1.0-linux.tar.gz      ← platform-agnostic archive
```

The `--require-tools` flag (P-09) is the difference between "silently
skipped AppImage when `appimagetool` is missing" and "hard-fail so
you know the artifact is incomplete." **Always set it in CI.**

The Linux CI job in `.github/workflows/ci.yml` exercises exactly this
flow on every main build and uploads both artifacts.

## Why AppImage?

AppImage is the v0.2 Linux golden path because:

- **No install required.** Run `./MyApp.AppImage` and you're done.
- **Single file.** Easy to upload, easy to mirror, easy to sign.
- **FHS-like layout.** Matches what Ferrumite's binary-discovery
  logic already supports (`<exe_dir>/bin/ferrum-helper`).
- **No sandbox surprises.** Snap's `strict` confinement and
  Flatpak's `finish-args` both need app-specific tuning that we
  can't get right for v0.2. The bundler still produces Snap and
  Flatpak artifacts — they're opt-in via `--target linux-snap` /
  `--target linux-flatpak` — but the default Linux target is
  AppImage for v0.2.

Snap and Flatpak ship when the project opts in by setting
`build.linux_target = "snap"` (or `flatpak`) in `ferrum.config.json`.

## Smoke-testing a Linux artifact

```bash
# Confirm the AppImage is a real ELF file, not an empty stub.
file target/release/bundle/minimal-0.1.0-x86_64.AppImage

# Smoke-run it under xvfb (no display required).
xvfb-run -a ./target/release/bundle/minimal-0.1.0-x86_64.AppImage \
  --smoke-test-exit-after 5s
```

The CI job in `.github/workflows/ci.yml` does both checks (file type +
`xvfb-run` smoke) so a broken artifact fails the build before any
human downloads it.
