# ferrum-plugin-sqlite

Official SQLite WASI plugin for Ferrumite. It confines database files to the worker's preopened directory and exposes `execute` and `query` operations through the standard `run` ABI.

Build it with `cargo build --target wasm32-wasip1 --release -p ferrum-plugin-sqlite`.

For NPM publication, copy the artifact to `dist/ferrum_plugin_sqlite.wasm`; `package.json` declares that path for Ferrumite's automatic plugin discovery.

Invoke it with `plugin.invoke` using `{ "plugin_id": "ferrum-plugin-sqlite", "command": "run", "args": { "operation": "query", "database": "app.db", "sql": "SELECT 1" } }`.
