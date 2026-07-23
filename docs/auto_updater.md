# Auto-updater

Ferrumite ships a self-contained auto-updater (`ferrum-updater` crate)
that fetches, verifies, and atomically-swaps signed release bundles.

## Endpoints

Your release server must expose two URLs:

```
GET {endpoint}/manifest/{channel}.json   # signed manifest
GET {endpoint}/bundle/{version}          # signed binary payload (tar.gz / raw / ...)
```

`channel` is one of `stable`, `beta`, `nightly`, ... — whatever you
choose. The manifest payload looks like:

```json
{
  "version": "1.2.3",
  "channel": "stable",
  "min_supported": "1.0.0",
  "signed_url": "https://cdn.example.com/myapp/1.2.3.tar.gz",
  "signature_algo": "ed25519",
  "signature_b64": "BASE64...",
  "sha256": "HEX...",
  "size_bytes": 12345678,
  "release_notes": "Bug fixes",
  "mandatory": false
}
```

`signature_b64` is the ed25519 signature over the canonical JSON
serialization of all OTHER fields, sorted alphabetically by key, in
the form `key=value\n` per field. **The signer and verifier must
agree on this pre-image or every manifest is rejected.** The
`verify_manifest_signature` helper in `ferrum-updater::verify`
documents the exact byte layout.

## Supported Bundle Formats

The updater natively supports three payload formats, specified in the manifest (or its platform entries):
- **`tar.gz`**: Extracted into the staging directory with zip-slip path traversal rejection and Unix executable bit preservation.
- **`zip`**: Extracted into the staging directory with zip-slip path traversal rejection and Unix executable bit preservation.
- **`raw`**: Staged directly without extraction (only suitable for single-binary CLI tools, **not** recommended for Ferrumite GUI apps).

## Dual-Binary Install Layout (App + Helper)

Ferrumite apps ship as a **dual-binary layout** (the main app executable + `ferrum-helper`). 
To ensure both binaries remain perfectly synchronized and avoid "mismatched helper" crashes:

1. **Bundle both**: Your `tar.gz` or `zip` update bundle **must** contain both the main executable and `ferrum-helper` (along with `ui/`, `ferrum.config.json`, etc.).
2. **Atomic Swap**: When the update is applied, the framework performs an atomic directory swap. The entire `current/` directory is moved to `.previous-build/`, and the new extracted bundle takes its place. This guarantees that `main` and `ferrum-helper` are replaced in exactly the same transaction.
3. **Rollback**: If the new build crashes, the rollback mechanism swaps `.previous-build/` back to `current/`, restoring both the old main app and its exactly matching `ferrum-helper`.

## Configuring the framework

Add an `updater` block to `ferrum.config.json`:

```json
{
  "updater": {
    "endpoint": "https://updates.example.com",
    "channel": "stable",
    "pubkey_b64": "BASE64...",
    "check_on_launch": true,
    "auto_apply": "on-quit",
    "rollback_window_secs": 30,
    "enforce_signature": true
  }
}
```

Field reference:

| Field                 | Type           | Default      | Meaning                                                                                          |
| --------------------- | -------------- | ------------ | ------------------------------------------------------------------------------------------------ |
| `endpoint`            | string         | `""`         | Base URL of the release server. Empty = updater disabled.                                        |
| `channel`             | string         | `"stable"`   | Which channel manifest to fetch. JS can override per-call via `window.ferrum.updater.check({ channel: 'beta' })`. |
| `pubkey_b64`          | base64 string  | `""`         | The ed25519 public key used to verify manifest signatures.                                       |
| `check_on_launch`     | bool           | `false`      | If true, perform a check at boot after the first WebView frame.                                  |
| `auto_apply`          | enum           | `"on-quit"`  | `on-launch` / `on-quit` / `manual`. Strategy for applying a staged download.                     |
| `rollback_window_secs`| u32            | 30           | Seconds the new build can run without `mark_good` before rollback.                               |
| `enforce_signature`   | bool           | `true`       | If false, unsigned manifests are accepted (NOT recommended for production).                      |

## JS API

```js
// 1. Check
const r = await window.ferrum.updater.check({ channel: 'beta' });
//   { ok: true, available: true, manifest: { version, channel, ... } }
//   { ok: true, available: false }

// 2. (Optional) Listen for "available" push events
const off = window.ferrum.updater.onAvailable(({ manifest }) => {
  showToast(`Update available: ${manifest.version}`);
});

// 3. Start download (streams progress)
window.ferrum.updater.download(manifest, 'on-quit').then(...);
//   { ok: true, phase: 'downloading' }

// 4. Subscribe to per-chunk progress
const offProgress = window.ferrum.updater.onProgress(p => {
  // p = { phase, percent, downloaded, total, note }
  progressBar.value = p.percent;
});

// 5. Manual strategy overrides
await window.ferrum.updater.applyNow('on-launch');
//  → atomic swap happens on next launch

// 6. Cancel mid-download
await window.ferrum.updater.cancel();

// 7. Lifecycle events
window.ferrum.updater.onApplied(({ version, strategy }) => { /* ... */ });
window.ferrum.updater.onRolledBack(({ previousVersion, reason }) => { /* ... */ });
window.ferrum.updater.onFailed(({ phase, note }) => { /* ... */ });
```

## Staging strategy

Three strategies control when the staged bundle replaces the running
binary:

- **`on-launch`** — swap at the next process launch (simplest; user
  closes + reopens the app).
- **`on-quit`** — swap when the user closes the last window. The
  download happens in the background; the swap is atomic on quit.
- **`manual`** — download + stage; the user must call
  `applyNow()` from JS to commit the swap.

## Rollback

`ferrum-updater::RollbackRegistry` tracks per-build liveness. Each
boot the framework:

1. Records the current build in `<app_dir>/.rollbacks/state.json`.
2. Starts a watchdog thread that watches for `mark_good()`.
3. If `rollback_window_secs` elapses without a `mark_good` (or the
   process crashes within that window), the registry flags the build
   as bad.
4. On the *next* boot, if the registry says the current build is bad,
   the framework restores `.previous-build/` and re-launches.

The watchdog window is short (default 30 seconds) because the
"crash on first launch" case is the only one we can auto-recover
from without user input.

## Streaming progress

The download loop calls `bytes_stream()` on the underlying `reqwest`
response and processes one 64 KiB chunk at a time:

```rust
let mut stream = resp.bytes_stream();
while let Some(chunk) = stream.next().await {
    hasher.update(&chunk?);    // incremental SHA-256
    file.write_all(&chunk?)?;  // write-through to staging/
    sink.on_bytes(downloaded, total);  // per-chunk IPC progress
    if runtime.is_cancelled() { break; }
}
```

This means the UI sees byte-by-byte progress events from the moment
the connection is established; we never buffer the entire bundle in
memory before hashing or counting.

## Threat model

| Threat                                | Defense                                                      |
| ------------------------------------- | ------------------------------------------------------------ |
| Forged manifest                       | ed25519 signature over canonical JSON                       |
| Bundled payload swapped with malware  | SHA-256 verified after download (mismatch → reject + cleanup)|
| MITM serving stale manifest to old app| `min_supported` field — server can refuse to acknowledge EOL versions |
| Bundle installed but crashes on boot  | `RollbackRegistry` + watchdog window                        |
| User cancels mid-download             | `runtime.request_cancel()` polled per chunk                 |

## Examples

A minimal `examples/auto_updater_test` app lives in the workspace.
It writes a fake "current" build, then synthesizes a signed manifest
in-process and exercises the IPC pipeline.