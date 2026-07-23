# Ferrumite Install Layout

Ferrumite is a dual-binary framework. A fully packaged application consists of the main application executable and the `ferrum-helper` binary.

To ensure correct execution across different environments, Ferrumite locates the `ferrum-helper` binary using the following priority order:

1. **Explicit Configuration:** If `AppBuilder::helper_binary_path(path)` was called, this explicit path is used.
2. **Next to the Main Executable:** The standard production layout where `ferrum-helper` (or `ferrum-helper.exe` on Windows) is placed in the exact same directory as the main executable.
3. **`bin/` Subdirectory:** Often used in Linux/macOS standard packaging (like AppImage, or FHS structures). Ferrumite checks `<executable_dir>/bin/ferrum-helper`.
4. **macOS Frameworks Directory:** In a macOS `.app` bundle, if the main executable is in `Contents/MacOS`, the framework will also check `Contents/Frameworks/ferrum-helper`.
5. **Development Layout (`cargo run`):** When launched via `cargo run`, the `CARGO_MANIFEST_DIR` environment variable is present. The framework falls back to locating (and optionally compiling) the helper in the `target/debug/` or `target/release/` directories at the workspace root.
