# Ferrumite FS WASM + Native Dialog Handoff

## Safety checkpoint

- Existing checkpoint commit: `c60274c wip(unsafe): checkpoint fs wasm and native dialog integration`
- Changes after that checkpoint are currently uncommitted Clippy cleanup.
- Do not discard or reset the worktree.
- Do not create the final production commit until every `AGENTS.md` gate passes.

## Runtime behavior already verified

The following path was manually proven in the minimal application:

1. Frontend opens the native file dialog.
2. Main imports the selected regular file into the isolated plugin data directory.
3. The FS WASM worker reads `imports/selected.txt` through its WASI preopen.
4. The plugin response resolves the frontend Promise.
5. The UI receives the file text.
6. Servo WebView console messages appear in the terminal.

Observed successful result:

```text
[WebView][log][main] [minimal] WASM filesystem result {"content": "Hello.\nThis is boss\n\nI am vague\n"}
```

## Implemented architecture

### Native dialog → isolated plugin import

- Added capability-gated `plugin:import-file`.
- Validates configured plugin ID and relative destination.
- Accepts regular files only.
- Applies a 48 KiB import limit.
- Copies selected files into the plugin's private data directory.
- Does not expose the selected absolute host path to WASM.
- JS API: `window.ferrum.plugin.importFile(pluginId, destination)`.

### FS WASM plugin

- Real `cdylib`/WASM guest implementation.
- Operations: list, read text/bytes, write text/bytes, stat.
- Rejects absolute paths, parent traversal, and symlink escape.
- Bounded reads and directory entries.
- Exports `run(ptr, len, out_ptr, out_cap)`.
- Exports guest-owned `ferrum_alloc`/`ferrum_dealloc`.
- Worker no longer writes Rust guest input at linear-memory address zero.
- WASI preopens only the plugin data directory as `/tmp`.

### Plugin result routing

- Broker converts `PluginWorkerResult` into `PluginResponse`.
- Main also handles a direct `PluginWorkerResult` defensively and resolves the original App Promise.
- Success and error results are preserved in `{ok}` / `{err}` envelopes.

### Terminal WebView console

- Servo `WebViewDelegate::show_console_message` forwards a structured, bounded IPC payload.
- Main prints `[WebView][level][window] message`.
- Console messages are limited to 16 KiB with UTF-8-safe truncation.
- Temporary frontend invoke-based logging fallbacks were removed after native Servo logging was proven.

## Build/runtime details

The FS WASM artifact is separate from Rust application binaries.

```bash
cd /home/ahmedtrooper/ProgrammingFiles/FrameLevel/hvhgvh
cargo build --release --target wasm32-wasip1 -p ferrum-plugin-fs
cp target/wasm32-wasip1/release/ferrum_plugin_fs.wasm \
  examples/minimal/target/wasm32-wasip1/release/ferrum_plugin_fs.wasm
cargo build -p ferrum-helper
cd examples/minimal
FERRUMITE_SKIP_SANDBOX=1 cargo run -p minimal
```

`cargo run -p minimal` may not rebuild the separate `ferrum-helper` binary, so rebuild it explicitly after changes in helper-owned `ferrum-core` paths such as the plugin worker.

## Gates already reached

- `cargo fmt --all -- --check`: passed before the current Clippy-cleanup edits.
- `cargo check --workspace --all-targets`: passed before the current Clippy-cleanup edits.
- FS plugin unit tests: 4 passed.
- Bun API TypeScript build: passed.
- Bun API shim drift test: passed.
- Manual native dialog + WASM read + terminal logging: passed.

All gates must be rerun after cleanup finishes.

## Clippy cleanup completed after checkpoint

- Ran `cargo clippy --fix --workspace --all-targets --all-features --allow-dirty --allow-staged -- -D warnings` and reviewed/continued its edits.
- Collapsed mechanical control flow in several crates.
- Fixed shared-memory `mut_from_ref` design by replacing mutable slice return with bounded raw copying API `write_unchecked` plus explicit safety contract.
- Added missing sandbox `# Safety` documentation.
- Changed PAC handling to rebuild a Boa context per evaluation instead of sharing a non-`Send`/`Sync` context in `Arc<Mutex<_>>`.
- Replaced process registry's ten-argument constructor with a `SpawnSpec` reference.
- Added config-listener type alias.
- Fixed OS dialog unwrap and test default initializers.
- Added `ShmRegistry::is_empty`.
- Renamed `BundleFormat::from_str` to `from_name`.
- Applied CLI `slice::from_ref` fixes and small test-only lint fixes.

## Immediate remaining Clippy issue

The last Clippy run stopped on three now-unused imports in:

`crates/ferrum-single-instance/src/lib.rs`

Remove:

```rust
Path
Arc
parking_lot::Mutex
```

Keep `PathBuf`.

Then rerun:

```bash
cargo fmt --all
cargo clippy --workspace --all-targets --all-features --message-format=short -- -D warnings
```

Clippy may reveal additional layers after those imports are removed. Fix them minimally and rerun until clean. Do not suppress warnings unless there is a concrete API reason and the suppression is narrowly justified.

## Required final gates

Run in this exact order:

```bash
cargo fmt --all -- --check
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test -p ferrum-plugin-fs
cargo test -p ferrum-core plugin_worker
cargo test --workspace --all-features
BUN_TMPDIR=/tmp BUN_INSTALL=/tmp/bun-install bun run --cwd packages/api build
BUN_TMPDIR=/tmp BUN_INSTALL=/tmp/bun-install bun run --cwd packages/api test
git diff --check
git status --short
git diff --stat
```

Some IPC tests may fail inside the restricted sandbox because `ipc-channel` cannot create its local socket. If that occurs, rerun the same test outside the sandbox with approval and record the result. Do not claim success based only on an environment failure.

## Final review requirements

- Review every auto-fixed file in `git diff` before committing.
- Confirm no temporary fallback console command remains (`webview:console` invoke handler should not exist).
- Confirm only the native `WebViewConsole` message path remains.
- Confirm no duplicate terminal output occurs.
- Confirm the WASM config path and copied artifact behavior are intentional.
- Confirm no debug-only or placeholder code remains.
- Check for unrelated auto-fix changes and ensure each is justified by the strict Clippy gate.

## Commit policy

Do not amend or delete the WIP checkpoint unless explicitly requested.

After all required gates pass, create a production Conventional Commit for the cleanup/finalization. Suggested message:

```text
fix(plugins): finalize isolated fs wasm and native file import
```

If the post-checkpoint lint cleanup is too broad for that message, use a separate commit such as:

```text
chore: satisfy strict workspace quality gates
```

Only commit after every required gate passes.
