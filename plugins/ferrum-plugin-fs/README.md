# ferrum-plugin-fs

Official filesystem WASM plugin for Ferrumite. The plugin runs in a dedicated
PluginWorker process and can access only that worker's durable preopened data
directory. It does not receive ambient access to the application's filesystem.

## Build

```bash
rustup target add wasm32-wasip1
cargo build --release --target wasm32-wasip1 -p ferrum-plugin-fs
```

The artifact is written to
`target/wasm32-wasip1/release/ferrum_plugin_fs.wasm`.

## Configure

```json
{
  "plugins": {
    "strict": true,
    "instances": [
      {
        "id": "ferrum-plugin-fs",
        "path": "target/wasm32-wasip1/release/ferrum_plugin_fs.wasm",
        "permissions": []
      }
    ]
  }
}
```

No host capability is required. Paths are relative to the plugin's isolated
data directory. Absolute paths, parent traversal, and symlink escapes are
rejected. Text reads are capped at 48 KiB, binary reads at 12 KiB after JSON
expansion, and directory listings at 128 entries so a single invocation cannot
exceed the worker's 64 KiB response buffer.

## Invoke

```js
await window.ferrum.plugin.invoke("ferrum-plugin-fs", "run", {
  operation: "write_text",
  path: "settings/theme.txt",
  content: "dark"
});

const result = await window.ferrum.plugin.invoke("ferrum-plugin-fs", "run", {
  operation: "read_text",
  path: "settings/theme.txt"
});
```

Supported operations are `list`, `read_text`, `read_bytes`, `write_text`,
`write_bytes`, and `stat`. Binary values are JSON arrays of bytes. Errors are
returned as `{ "error": { "kind": "...", "message": "..." } }`.
