# ferrum-plugin-kv

Official persistent key-value WASI plugin for Ferrumite. Values are JSON, keys are deterministic, and writes use a temporary file followed by rename.

Build it with `cargo build --target wasm32-wasip1 --release -p ferrum-plugin-kv`.

For NPM publication, copy the artifact to `dist/ferrum_plugin_kv.wasm`; `package.json` declares that path for Ferrumite's automatic plugin discovery.

Invoke the plugin with `plugin.invoke` using command `run`. The JSON arguments accept operations `get`, `set`, `delete`, and `keys`, plus an optional relative `store` path. Example: `{ "plugin_id": "ferrum-plugin-kv", "command": "run", "args": { "operation": "set", "key": "theme", "value": "dark" } }`.
