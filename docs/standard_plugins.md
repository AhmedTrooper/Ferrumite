# Standard SQLite and KV plugins

Ferrumite ships two first-party persistence plugins:

- `ferrum-plugin-sqlite` provides SQLite `execute` and `query` operations.
- `ferrum-plugin-kv` provides persistent JSON `get`, `set`, `delete`, and `keys` operations.

Both plugins compile as `wasm32-wasip1` modules and use Ferrumite's standard `run` guest ABI. Their data paths are relative to the plugin worker's durable `FERRUM_APP_DATA` directory (with `/tmp` as a development fallback); absolute paths and parent traversal are rejected.

## Build

Install the Rust target:

```bash
rustup target add wasm32-wasip1
```

The KV plugin is pure Rust:

```bash
cargo build --release --target wasm32-wasip1 -p ferrum-plugin-kv
```

SQLite compiles its bundled C source and therefore also requires a WASI SDK/sysroot. Set `WASI_SDK_PATH` to a cross-platform WASI SDK installation before building:

```bash
export WASI_SDK_PATH=/path/to/wasi-sdk
export WASI_SYSROOT="$WASI_SDK_PATH/share/wasi-sysroot"
cargo build --release --target wasm32-wasip1 -p ferrum-plugin-sqlite
```

## Mount

Add the artifacts to `ferrum.config.json` with no host capabilities. The workers only access their preopened data directory:

```json
{
  "plugins": {
    "strict": true,
    "instances": [
      {
        "id": "ferrum-plugin-sqlite",
        "path": "target/wasm32-wasip1/release/ferrum_plugin_sqlite.wasm",
        "permissions": []
      },
      {
        "id": "ferrum-plugin-kv",
        "path": "target/wasm32-wasip1/release/ferrum_plugin_kv.wasm",
        "permissions": []
      }
    ]
  }
}
```

## SQLite

Create a table or modify data:

```js
await window.ferrum.invoke("plugin.invoke", {
  plugin_id: "ferrum-plugin-sqlite",
  command: "run",
  args: {
    operation: "execute",
    database: "app.db",
    sql: "CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT)"
  }
});
```

Query data:

```js
const result = await window.ferrum.invoke("plugin.invoke", {
  plugin_id: "ferrum-plugin-sqlite",
  command: "run",
  args: {
    operation: "query",
    database: "app.db",
    sql: "SELECT key, value FROM settings ORDER BY key"
  }
});
```

The query result contains `columns` and `rows`. SQLite integers, reals, text, nulls, and blobs are converted to JSON; blobs are arrays of byte values.

## Key-value store

Store any JSON value:

```js
await window.ferrum.invoke("plugin.invoke", {
  plugin_id: "ferrum-plugin-kv",
  command: "run",
  args: {
    operation: "set",
    store: "settings.json",
    key: "theme",
    value: { mode: "dark", contrast: "high" }
  }
});
```

Use `operation: "get"` or `operation: "delete"` with a `key`. Use `operation: "keys"` without a key to list keys in deterministic lexical order.

KV writes serialize to a sibling temporary file and rename it over the store, preventing partially written JSON from becoming the active store after an interrupted write. SQLite rejects `ATTACH` and `DETACH`, preventing SQL from opening a second database outside the selected path boundary.

## Distribution

The release artifacts are designed for the NPM discovery pipeline documented in `docs/developer_cli.md`: place one WASM file in an `@ferrumite/plugin-*` package and declare it at `ferrumite.plugin.wasm` in `package.json`. The CLI discovers the package and adds a deny-by-default plugin instance.
