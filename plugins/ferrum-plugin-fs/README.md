# ferrum-plugin-fs

WASI plugin for file system access in Ferrumite.

## Build Recipe

To build this plugin as a WASM artifact for production:

```bash
cargo build --target wasm32-wasip1 --release
```

This will output the `.wasm` file to `target/wasm32-wasip1/release/ferrum_plugin_fs.wasm`, which matches the default path in `ferrum.config.json`.

Alternatively, you can build all configured plugins from the root project using the Ferrumite CLI:

```bash
ferrumite build --with-plugins
```
