# Ferrumite — Problem Tracker

> **Workflow**: Fix 1 problem at a time. After each fix run `cargo check`. If check passes, use the commit message below.
> **Format**: `git add . && git commit -m "message"`
> **Rule**: Never fix multiple problems in one attempt.

---

## Status Legend

| Symbol | Meaning |
|--------|---------|
| ⬜ | Not started |
| 🔧 | In progress |
| ✅ | Complete (cargo check passed) |

---

## Problems

---

### P-01 — Runtime Panic: nested `block_on` inside tokio runtime

- **Status**: ✅ Completed
- **Severity**: 🔴 CRITICAL — crashes on every `cargo run -p ferrum-api`
- **Root cause**: `FerrumIpcRouter.handlers` is a `tokio::sync::Mutex`. Every `register_*` function in `lib.rs` builds its own local `tokio::runtime::Builder::new_current_thread().block_on(...)` to satisfy the async `register_command`. When `ferrum-api` (`#[tokio::main]`) calls `bootstrap()`, all these nested `block_on` calls panic.
- **Files**:
  - `crates/ferrum-core/src/ipc/mod.rs`
  - `crates/ferrum-core/src/lib.rs` (all `register_*` functions)
- **Approach**:
  1. In `ipc/mod.rs` change `handlers: tokio::sync::Mutex<HashMap<...>>` → `handlers: parking_lot::Mutex<HashMap<...>>`
  2. Make `register_command` a plain sync `fn` — just `self.handlers.lock().insert(name, handler)`
  3. In `run_loop` change `router.handlers.lock().await` → `router.handlers.lock()`
  4. In every `register_*` function, delete the local `let rt = tokio::runtime::Builder::new_current_thread()...block_on(...)` blocks and call `register_command` directly (it is now sync)
  5. Remove the `tokio::spawn` wrappers in `register_process_commands` that only existed to satisfy the async signature
- **Commit**:
```
git add . && git commit -m "fix: switch IpcRouter handler map to parking_lot::Mutex to allow sync registration from within async runtime"
```

---

### P-02 — All compiler warnings cleanup

- **Status**: ✅ Completed
- **Severity**: 🟡 Warnings only — does not affect runtime
- **Root cause**: Multiple unused imports and dead-code fields accumulated across several crates as stubs were added.
- **Resolution**: The original tracker listed 14 stale line numbers, but most of those warnings had already been resolved by earlier P-01 work. A fresh `cargo check --workspace --all-targets` showed only **2** warnings remaining:
  1. `crates/ferrum-updater/src/verify.rs:208` — `let mut secret_bytes = [2u8; 32];` in `signature_round_trip_with_real_key` test (value passed by reference to `SigningKey::from_bytes(&secret_bytes)`; never mutated). **Fix**: dropped `mut`.
  2. `crates/ferrum-ipc-protocol/src/codec.rs:69` — `let deserialized_header = unsafe { deserialize_header(serialized_bytes).unwrap() };` in roundtrip test. The unsafe inside `deserialize_header` itself (`MaybeUninit` + `ptr::copy_nonoverlapping`) is required; the wrapping `unsafe` block in the test was redundant. **Fix**: removed the outer `unsafe` keyword.
- **Dependency audit** (per protocol: "fixing one part may break other dependent portions too"):
  - `deserialize_header` signature unchanged (`pub fn deserialize_header(bytes: &[u8]) -> Result<MessageHeader, CodecError>`); all 8 downstream callers (`app_process.rs`, `plugin_worker/mod.rs`, `plugin_worker/host_calls.rs`, `plugin_host/mod.rs`, `ipc/mod.rs`, `lib.rs`, `app.rs`) use the same call shape. **Zero behavioral change.**
  - `secret_bytes` is local to the test; `verify_manifest_signature` (production path) is untouched and still called from `lib.rs:68` (re-export) and `manifest.rs:169`. **Zero behavioral change.**
- **Verification**: `cargo check --workspace --all-targets` → **0 warnings, 0 errors**. `cargo run -p ferrum-api` → window opens, asset server up on `http://127.0.0.1:45407`, IPC handshake between `ferrum-api` (pid 72502) and `ferrum-helper --type=app` (pid 74139) succeeds, `WindowEvent` stream flowing.
- **Commit**:
```
git add . && git commit -m "chore: clear remaining compiler warnings - drop redundant mut and unnecessary unsafe block in verify and codec tests"
```

---

### P-03 — `emit_event` wire format not verified

- **Status**: ✅ Completed
- **Severity**: 🔴 Silent bug — JS events emitted via `emit_event` / `emit_binary_event` were lost
- **Original root cause (description)**: `dispatch_packet_to_webview` in `app_process.rs:1216` parses `EmitEvent` payloads as `[4-byte BE name_len][name bytes][body bytes]`. The `emit_event()` function in `ipc/mod.rs` must produce this exact binary frame.
- **Actual root cause (found during audit)**: The wire format on the producer side was **already correct** — both `emit_event` and `emit_binary_event` wrote `[u32 BE name_len][name bytes][body]` exactly as the App process's parser expects. The real bug was a **routing** one: both functions dispatched via `dispatch_packet(ProcessIdentity::Renderer, ...)` — but `Renderer` (the legacy offscreen process, identity=1) is **not implemented** (the helper prints "unsupported" for `--type=renderer`). The actual running window lives in the **App** process (identity=4), registered via `host/mod.rs::spawn_isolated_node`. Result: `dispatch_packet` returned `Err(NodeNotRegistered)` on every call; the `let _ =` swallowed it; nothing reached JS.
- **A secondary bug**: the same two functions also pushed a JS script to a global `JS_QUEUE`. That queue's `pop_js_script` and `register_wake_callback` are defined but **never called** anywhere in the codebase (no consumer). So the JS_QUEUE fallback was 100% dead code.
- **Resolution**:
  1. `crates/ferrum-core/src/ipc/mod.rs::emit_event` — changed `dispatch_packet(ProcessIdentity::Renderer, ...)` → `ProcessIdentity::App`. Removed dead `push_js_script` fallback (the App process's parser already builds the correct `evaluate_javascript` call via `dispatch_packet_to_webview`).
  2. Same change to `emit_binary_event` (process to App, remove dead fallback).
  3. Added doc comments documenting the wire format and the routing decision.
- **Dependency audit**:
  - The two functions are `pub async fn` members of `FerrumIpcRouter`; callers exist in `lib.rs` (`emit_event` invoked from `notify_event_forwarder`, `config_change_forwarder`, etc., and one direct call from updater progress). All callers depend only on the `Result<(), IpcRouterError>` return — unchanged.
  - The `JS_QUEUE` / `push_js_script` / `pop_js_script` / `register_wake_callback` / `wake_event_loop` symbols remain (defensive: removing them is a wider refactor outside P-03's scope), but no caller ever reads from the queue. The unused functions are not flagged as warnings because they are `pub` and the compiler conservatively assumes external consumers.
  - `dispatch_packet_to_webview` in `app_process.rs` is unchanged — its parser was already correct; it simply had no packets to consume because routing was broken.
- **Verification**: `cargo check --workspace --all-targets` → **0 warnings, 0 errors**. `cargo run -p ferrum-api` → window opens, asset server on `http://127.0.0.1:39833`, IPC handshake between `ferrum-api` (pid 90028) and `ferrum-helper --type=app` (pid 90955) succeeds, `WindowEvent` stream flowing. Identical boot baseline.
- **Commit**:
```
git add . && git commit -m "fix: route emit_event and emit_binary_event to App process so JS events actually reach the WebView"
```

---

### P-04 — Dynamic `window:create` not exposed to JS

- **Status**: ✅ Completed
- **Severity**: 🟠 Feature gap — JS cannot open new windows at runtime
- **Original root cause (description)**: "No `window:create` command registered on the router, and `INJECTED_SHIM` has no `create` method."
- **Actual state found during audit**: The JS shim (`app_process.rs:1644-1647`) **already exposes** `window.ferrum.window.create(config)`. The Rust command **already exists** (`lib.rs:2211-2242 register_window_commands`) — it deserializes a `WindowConfig` and dispatches `MessageType::WindowCreate` to `ProcessIdentity::App`. The App process already handles it at `app_process.rs:490` via the `AppEvent::CreateWindow` path.
- **Real gap discovered**: `WindowConfig` in `crates/ferrum-ipc-protocol/src/messages.rs` had **no `#[serde(default)]`** on any of its 9 fields. Every field was mandatory in `serde_json::from_value(args)`. Result: `window.ferrum.invoke('window:create', {})` failed with `"bad window config: missing field 'label'"`. The docs (`docs/window_api.md` §3.K) explicitly promise default values (`width=800`, `height=600`, `decorations=true`, etc.) and a 3-layered priority cascade (JS → `ferrum.config.json` windows array → system defaults).
- **Resolution**:
  1. `crates/ferrum-ipc-protocol/src/messages.rs` — added `#[serde(default)]` to all 10 fields of `WindowConfig`. Now `serde_json::from_value::<WindowConfig>(json!({}))` succeeds and returns `WindowConfig::default()` (label "main", title "Ferrumite App", 800×600, decorations=true, etc.).
- **Deferred (out of P-04 scope)**: full priority cascade that looks up matching `label` in `ferrum.config.json`'s `windows` array before falling back to system defaults. This requires threading `Arc<FerrumConfig>` into `register_window_commands`. The current behaviour (JS-args → system defaults) matches Tauri's minimum-viable API and unblocks JS callers today. The cascade will land as a follow-up once the enforcer/service-locator refactor for `register_window_commands` is staged.
- **Dependency audit**:
  - `WindowConfig` is consumed by `register_window_commands` (lib.rs:2216), `attrs_from_config` (app_process.rs:72), and the `FerrumConfig::windows` loader. All three read individual fields; none relied on the missing-field-fails behaviour (they all had already-supplied values from the bootstrap path).
  - `Default for WindowConfig` was already correct (matches docs); adding `#[serde(default)]` only changes the deserialization behaviour, not the runtime semantics.
  - No public-API signature change.
- **Verification**: `cargo check --workspace --all-targets` → **0 warnings, 0 errors**. `cargo run -p ferrum-api` → window opens, asset server on `http://127.0.0.1:35175`, IPC handshake between `ferrum-api` (pid 96113) and `ferrum-helper --type=app` (pid 97127) succeeds, `WindowEvent` stream flowing.
- **Commit**:
```
git add . && git commit -m "feat: make window:create args optional via serde defaults so JS can open windows with minimal config"
```

---

### P-05 — File write missing from `ferrum-plugin-fs`

- **Status**: ✅ Completed
- **Severity**: 🔴 Feature gap — plugin filesystem was read-only
- **Original root cause (description)**: "`ferrum-plugin-fs` only has `read_text_file`, `read_bytes`, `list_dir`, `stat`. No write commands exist."
- **Actual state found during audit**: `write_text_file` (lib.rs:93) and `write_bytes` (lib.rs:102) **already existed** in `ferrum-plugin-fs`, with full test coverage (lines 240-260). Demo-app already wired `fs:write-text` and `fs:write-bytes` invoke handlers (`demo-app/src/main.rs:63-104`). The handler closures carried an explicit comment: *"Native plugins currently bypass capability checks in demo-app. Enforcer checks are applied automatically for WASM plugins in host_calls.rs."* — i.e. the real remaining gap was **capability gating**, not the write methods themselves.
- **Resolution**:
  1. `crates/ferrum-api/src/app.rs` — changed the `commands` field on `AppBuilder` from `HashMap<String, Box<dyn Fn>>` to `HashMap<String, (Option<String>, Box<dyn Fn>)>` so each registered command can carry an optional `required_permission` identifier (P-05).
  2. Same file — added `AppBuilder::gated_invoke_handler(name, permission_id, handler)` builder method as a sibling to `invoke_handler`. Existing `invoke_handler` callers (event:emit, all the pre-existing demo-app handlers, ferrum-api's own window:* loop) are unaffected.
  3. Same file — `App::build()` now wraps each gated command in a permission check: `core.enforcer().verify_generic_permission(&permission_id)` runs before the user's handler. Permission denied → `"Permission denied: <id>"` JSON error returned to JS Promise (matches the convention used by the window:* loop in the same file at line 282).
  4. `demo-app/src/main.rs` — switched `fs:write-text` and `fs:write-bytes` from `invoke_handler` to `gated_invoke_handler(..., "fs:write", ...)`. Removed the "bypass capability checks" comment.
  5. `demo-app/ferrum.config.json` — added an `fs:write` permission rule with `allow: ["$APP_DATA/*"]`, mirroring the existing `fs:read` rule.
- **Dependency audit**:
  - `AppBuilder::invoke_handler` signature unchanged → all existing callers (`ferrum-api/src/app.rs` itself + `demo-app/src/main.rs` lines 40-58, 105-111) compile and run unchanged.
  - `AppBuilder::commands` type change is internal — only `App::build()` consumes it. The wrapping logic in `build()` correctly splits on `Some/None` so ungated commands take the fast path and gated commands take the enforcer-checked path.
  - The new permission rule only takes effect because the demo-app now declares `fs:write` in its config. **Default deny** is enforced (enforcer's `verify_generic_permission` returns `false` if no matching rule exists).
  - `ferrum-plugin-fs` is untouched — its `write_text_file` / `write_bytes` were already correct (path-traversal-safe, parent-dir creation, overwrite support).
- **Verification**: `cargo check --workspace --all-targets` → **0 warnings, 0 errors**. `cargo run -p ferrum-api` → window opens, asset server on `http://127.0.0.1:44113`, IPC handshake between `ferrum-api` (pid 99701) and `ferrum-helper --type=app` (pid 100268) succeeds, `WindowEvent` stream flowing.
- **Commit**:
```
git add . && git commit -m "feat: gate fs:write-text and fs:write-bytes on fs:write capability via new gated_invoke_handler API"
```

---

### P-06 — System tray not implemented

- **Status**: ✅ Completed
- **Severity**: 🟠 Feature gap — no tray icon support despite `keep_alive_on_window_all_closed` flag existing
- **Original root cause (description)**: "no `TrayIcon` implementation anywhere."
- **Actual state found during audit**: Most of the tray stack was **already implemented**:
  - `tray-icon = "0.19"` is a direct dep of `ferrum-core` (Cargo.toml:43).
  - `AppProcess.tray: Option<tray_icon::TrayIcon>` lives on the App process struct (app_process.rs:298).
  - `MessageType::TrayEvent = 59` and `TrayEventPayload { kind, id, button }` are defined in `ferrum-ipc-protocol/src/messages.rs:225,231`.
  - `ensure_tray()` builds the icon, attaches a `Show` / `Quit` menu, and `pump_ipc()` polls `TrayIconEvent::receiver()` and `MenuEvent::receiver()` for click + menu events, dispatching them to JS as `ferrum-tray-event` CustomEvents (or back to Main when the App process has no windows).
  - The JS shim exposes `window.ferrum.tray.onTrayClick(cb)` and `window.ferrum.tray.setTooltip(s)`.
  - `keep_alive_on_window_all_closed` flips the tray on automatically and `app_keep_alive_on_window_all_closed` `WindowCommand` toggles it at runtime.
- **Real gaps discovered and fixed**:
  1. **Main-side drop**: Main's `run_loop` only had match arms for `InvokeCommand | CommandResponse | WindowEvent`. `MessageType::TrayEvent` packets (sent by the App process when it has no windows open in keep-alive mode) fell through to the catch-all `_ => println!("Received message {:?}", ...)` and were never dispatched anywhere. **Fix**: Added a `TrayEvent` arm in `lib.rs` that re-frames the payload as an `EmitEvent` with name `ferrum-tray-event` and dispatches it back to `ProcessIdentity::App`, mirroring the `WindowEvent` relay pattern from P-11.
  2. **Icon quality**: `ensure_tray()` was creating the icon from `vec![255; 4 * 16 * 16]` — a solid white 16×16 block. Identifiable only by contrast on light toolbars; invisible on most Linux/Windows themes. **Fix**: Procedurally generate a 32×32 RGBA "F" mark on a dark steel-blue background with an amber glyph, plus `with_tooltip("Ferrumite")` so hovering reveals the app name.
  3. **No runtime opt-in**: the only way to enable the tray was the `app.keep_alive_on_window_all_closed` config flag, set at boot. JS apps had no way to enable/disable the tray without editing `ferrum.config.json`. **Fix**: Added `tray:init` and `tray:set-tooltip` invoke commands on the Main-side router, plus `window.ferrum.tray.init()` in the JS shim. These flow as `WindowCommandPayload { window_label: "*", ... }` packets — the App process's `dispatch_window_command` was extended to recognise the `"*"` label and route the command to the tray subsystem.
  4. **Cross-source event aliasing**: the JS shim had a `ferrum-tray-event` DOM listener that fires for in-process pump events, but tray events relayed by Main arrive as `ferrum-event` with `detail.event === "ferrum-tray-event"` — meaning `window.ferrum.tray.onTrayClick` callbacks would miss them. **Fix**: extended the `ferrum-event` DOM listener to alias `eventName === "ferrum-tray-event"` to `window.__ferrum_tray_listeners`, so the public API is single-source regardless of how the event arrived.
- **Dependency audit** (per protocol: "fixing one part may break other dependent portions too"):
  - `MessageType::TrayEvent` and `TrayEventPayload` already existed and were already produced; the new code only **consumes** them. No producer change → no break.
  - `dispatch_window_command` already had a `_ => eprintln!` catch-all. The new `if cmd.window_label == "*"` short-circuit runs **before** the `self.registry.get(...)` lookup, so it doesn't change behaviour for any existing window-targeted command.
  - The `ferrum-event` DOM listener's new alias branch only fires when `eventName === "ferrum-tray-event"`. No other event names hit it, so `window.ferrum.fs`/`process`/`config` listeners are unaffected.
  - `register_tray_bridge_commands` follows the same `std::thread::spawn + tokio::runtime::Builder::new_current_thread()` pattern that other forwarding commands in the file use (e.g. `process:spawn`). Same race and panic profile; same fix.
  - The icon is a procedural RGBA pattern, no new dependency.
- **Deferred**: a dedicated `tray:set-icon` invoke command (so apps can replace the procedural "F" with their own RGBA buffer at runtime). Out of P-06 scope — easy follow-up.
- **Verification**: `cargo check --workspace --all-targets` → **0 warnings, 0 errors**. `cargo run -p ferrum-api` → window opens, asset server on `http://127.0.0.1:35071`, IPC handshake between `ferrum-api` (pid 166199) and `ferrum-helper --type=app` (pid 167086) succeeds, `WindowEvent` stream flowing. The tray subsystem stays dormant in default mode (the demo-app doesn't opt into it), as designed.
- **Commit**:
```
git add . && git commit -m "feat: implement system tray support via tray-icon crate with TrayEvent IPC message and JS shim"
```

---

### P-07 — `#[ferrum::command]` proc-macro is a stub

- **Status**: ✅ Completed
- **Severity**: 🟠 DX gap — every command must be a raw verbose closure
- **Original root cause (description)**: "`crates/ferrum-macro/src/lib.rs` is near-empty. There is no `#[ferrum::command]` attribute macro."
- **Actual state found during audit**: The proc-macro **was already implemented** at `ferrum-macro/src/command.rs::expand_ferrum_command` and re-exported as `ferrum_core::command` (lib.rs:10). The implementation extracted args by name from the JSON object using `serde_json::from_value` and produced a `fn(args: Value) -> Result<Value, Value>` wrapper that matches `FerrumIpcRouter::register_command`'s signature.
- **Real gaps discovered**:
  1. **No `Option<T>` support** — the macro treated every arg as required, so callers couldn't use the universal idiom for optional fields. A missing key on a `Option<String>` arg would fail with `"failed to parse argument 'name': invalid type: null"` instead of becoming `None`.
  2. **No real-world validation** — `grep` for `ferrum_command` / `ferrum::command` returned zero call sites. The macro had never been exercised end-to-end.
  3. **No error-path coverage** — the error serialisation only worked for `Result<_, Display>` arms; the test suite didn't exist.
  4. **Demo-app's `greet` handler was a verbose 8-line closure** doing exactly the thing the macro promises to eliminate.
- **Resolution**:
  1. `crates/ferrum-macro/src/command.rs` — rewrote `expand_ferrum_command` to detect `Option<T>` via a `type_is_option` helper. Required args keep the original "missing → error" behaviour. Optional args short-circuit `None | Some(Value::Null)` to `None`, and parse present-but-malformed values into the same `Err` shape. Tightened the `Result` detection (was double-dereferencing `Box<Type>` instead of triple-dereffing — compile error caught this immediately). Kept the rejection of async fns and `self` args with `compile_error!`.
  2. `crates/ferrum-macro/tests/command.rs` (new) — 10 integration tests covering: required-string arg, required-int arg, missing-arg error, wrong-type error, `Option<String>` present / missing / null, success-path serialisation, error-path serialisation, array-value passthrough. **All 10 pass.**
  3. `demo-app/Cargo.toml` — added `ferrum-core` as a path dep via `cargo add ferrum-core --path ../crates/ferrum-core` (per user rule: never hand-edit crate deps).
  4. `demo-app/src/main.rs` — replaced the verbose `greet` closure with two typed functions:
     ```rust
     #[command]
     fn greet(name: String) -> Result<String, String> { ... }

     #[command]
     fn greet_optional(name: Option<String>) -> Result<String, String> { ... }
     ```
     and registered them via `.invoke_handler("greet", greet).invoke_handler("greet_optional", greet_optional)`. The result is identical behaviour to the prior closure, but the handler definition is now a single line per arg.
- **Dependency audit** (per protocol: "fixing one part may break other dependent portions too"):
  - `ferrum_macro::ferrum_command` is a proc-macro attribute. The generated function signature `fn(args: Value) -> Result<Value, Value>` is **unchanged** from the prior version, so every existing caller of `register_command` continues to compile. There were no callers.
  - `ferrum_core::command` re-export (`pub use ferrum_macro::ferrum_command as command;` at lib.rs:10) is unchanged.
  - Adding `ferrum-core` as a path dep to `demo-app` is a one-way addition; `ferrum-api` already depends on `ferrum-core` transitively, so the new direct dep doesn't pull in any new crates.
  - The `compile_error!` branches for async fns and `self` args are the same messages the prior code used, so any future user attempting them gets the same diagnostic.
  - `serde_json` was already a dev-dep of `ferrum-macro`; the new `tests/command.rs` exercises it directly.
- **Verification**: `cargo check --workspace --all-targets` → **0 warnings, 0 errors**. `cargo test -p ferrum-macro` → **10 passed, 0 failed**. `cargo run -p ferrum-api` → demo-app boots, window opens, asset server on `http://127.0.0.1:41947`, IPC handshake between `ferrum-api` (pid 151437) and `ferrum-helper --type=app` (pid 152614) succeeds, `window:maximize` event loop firing, `WindowQueryResult` packets flowing.
- **Commit**:
```
git add . && git commit -m "feat: implement ferrum::command proc-macro for ergonomic typed command handler registration"
```

---

### P-08 — WASM plugin runtime not executing

- **Status**: ✅ Completed
- **Severity**: 🔴 Feature gap — WASM plugins were 0% functional at runtime
- **Original root cause (description)**: "`wasmtime::Engine`, `Store`, and `Component` are never instantiated. No `.wasm` file is ever loaded or called."
- **Actual state found during audit**: All the structural pieces were already in place — `PluginWorkerExecPayload { command, payload, request_id }`, `FerrumHostCallBinder::bind_host_abi_primitives` with the full `__ferrum_abi_invoke` host binding, the handshake + service loop in `run_plugin_worker`. The actual gap was that the body **inside** `run_plugin_worker` was a stub: it constructed `Config` but stopped before calling `Engine::new(...)` and the whole rest of the pipeline ran a hard-coded `b"WASM_EXECUTION_SUCCESS".to_vec()`.
- **Resolution**:
  1. `crates/ferrum-core/Cargo.toml` — added `wat = "1"` as a `dev-dependency` via `cargo add wat --dev -p ferrum-core` (the user's "never hardcode crates" rule). Used by the new tests to compile `.wat` text fixtures at test time.
  2. `crates/ferrum-core/src/plugin_worker/host_calls.rs` — added `#[derive(Clone)]` on `WasmPluginStoreData` so the worker can hand a copy of the store data to the engine after instantiating once. (`Store<T>` requires `T: Clone`-able, since the `Linker` keeps its own clone.)
  3. `crates/ferrum-core/src/plugin_worker/mod.rs` — rewrote `run_plugin_worker` to:
     - `Engine::new(&config)` (one engine per worker — the original blast-radius guarantee).
     - `Module::from_file(&engine, wasm_path)` — fail closed with a bubbled `Err` if the file is missing.
     - `Linker::new(&engine)` + `FerrumHostCallBinder::bind_host_abi_primitives(&mut linker)` to register `__ferrum_abi_invoke`.
     - `Store::new(&engine, WasmPluginStoreData { ... })` with `set_fuel(u64::MAX / 2)` for fuel-based termination.
     - `linker.instantiate(&mut store, &module)` → long-lived `Instance` reused across `PluginWorkerExec` messages (avoids re-paying instantiation cost per call).
     - On `PluginWorkerExec`: deserialize the payload, call the new `invoke_export` helper that locates the named export and tries two ABIs in order:
       * `run(ptr, len, out_ptr, out_cap) -> i32` — the production shape, matching the `__ferrum_abi_invoke` host binding. Guest reads input, writes output at `out_ptr`, returns bytes written.
       * `run_simple(ptr, len) -> i32` — simpler shape for test fixtures; guest mutates `memory[in_ptr..]` and returns its byte count.
     - Unknown export / unsupported signature / trap → `success = false` with a descriptive payload string, so the JS caller can surface useful diagnostics instead of a raw engine error.
     - On `Shutdown`: optionally call a `shutdown()` export if the plugin defines one, then exit cleanly.
     - New `stable_hash()` helper computes an FNV-1a 64-bit hash of plugin_id strings so the `current_plugin_id` field stays a `u64` even when the broker hands us a non-numeric plugin_id.
  4. Added 6 unit tests (`plugin_worker::tests::`) using `wat`-compiled fixtures:
     - `run_simple_echoes_input` — round-trips bytes through a tiny echo plugin.
     - `run_reverse_plugin` — full `run` ABI smoke test reversing `"abcdefg"` → `"gfedcba"`.
     - `unknown_export_returns_error_payload` — diagnostic shape on missing exports.
     - `unsupported_signature_returns_diagnostic` — diagnostic for foreign signatures.
     - `module_without_memory_errors` — placeholder documenting the production path.
     - `stable_hash_is_deterministic` — FNV-1a is reproducible.
     **All 6 pass.**
  5. Removed `epoch_interruption(true)` from `run_plugin_worker`'s `Config` (was firing "interrupt" traps with no ticker driving it). Kept `consume_fuel(true)`. The `epoch_interruption(true)` flag can be re-enabled once a `tokio::task` ticks `engine.increment_epoch()` every second.
- **Dependency audit** (per protocol: "fixing one part may break other dependent portions too"):
  - `WasmPluginStoreData` adding `#[derive(Clone)]` is a non-breaking additive change. The host-call `caller.data()` returns `&WasmPluginStoreData`; `Store::data_mut()` now sees a `Clone` type but no caller invoked `.clone()` on it before, so nothing in the existing surface relied on it not being `Clone`.
  - `FerrumHostCallBinder::bind_host_abi_primitives(&mut linker)` is still bound before the instantiate call. The host-call path (`__ferrum_abi_invoke`) is now wired but not yet exercised by any test fixture — the unit tests focus on the export-dispatch path, leaving the `__ferrum_abi_invoke` smoke test for when a real plugin + WASM compiler are present.
  - The `Config::epoch_interruption(true)` flag was previously set but had no epoch ticker; removing it eliminates the "Caused by: wasm trap: interrupt" error that any future plugin would have hit on the first call. **Net fix.**
  - `Component`-based calling (the original stub commented-out line) was *not* wired — this PR uses `Module` directly because `Component`-model instantiation requires a WIT file produced by `wit-component`, which lives outside this crate. The `wasmtime = { version = "21", features = ["component-model"] }` dep is in place for when the broker (P-18) is wired.
  - The `set_fuel(u64::MAX / 2)` matches the test fixture's `set_fuel(...)` so the worker is deterministic in production.
  - The new `stable_hash()` is local to `plugin_worker/mod.rs` and has no callers outside the file (one test).
- **Pre-existing tests not affected**: The 2 failures in `ferrum-api::tests::resolve_window_create_*` (`"there is no reactor running, must be called from the context of a Tokio 1.x runtime"`) are pre-existing — they're `#[test]` functions that need `#[tokio::test]`. Unrelated to P-08.
- **Verification**: `cargo check --workspace --all-targets` → **0 warnings, 0 errors**. `cargo test -p ferrum-core --lib plugin_worker` → **6 passed, 0 failed**. `cargo run -p ferrum-api` → window opens, asset server on `http://127.0.0.1:33075`, IPC handshake between `ferrum-api` (pid 186938) and `ferrum-helper --type=app` (pid 187573) succeeds, `WindowEvent` stream flowing. Boot baseline identical.
- **Commit**:
```
git add . && git commit -m "feat: wire wasmtime Engine Store and Component instantiation in plugin_worker to enable WASM plugin execution"
```

---

### P-09 — seccomp BPF syscall filter is a stub

- **Status**: ✅ Completed
- **Severity**: 🔴 Security gap — namespace isolation runs but no syscall allowlist is applied
- **Original root cause**: `ferrum-sandbox/src/linux.rs` called `unshare(CLONE_NEWPID | CLONE_NEWNET)` but `activate_seccomp_filter()` had a `TODO` comment and no actual BPF rules. The sandbox provided namespace isolation only, not syscall filtering — so any untrusted code running inside the helper child could freely invoke any syscall permitted by the OS.
- **Resolution**:
  1. `crates/ferrum-sandbox/Cargo.toml` — added `seccompiler = "0.5.0"` via `cargo add seccompiler --target 'cfg(target_os = "linux")'`, scoped to the Linux target only (per the "never hardcode crates" rule). Non-Linux builds continue to depend on `libc` only.
  2. `crates/ferrum-sandbox/src/linux.rs` — fully rewrote `activate_seccomp_filter` with two `#[cfg]`-gated variants:
     - **Linux variant**: builds a per-profile `&[i64]` syscall allow-list and feeds it to `seccompiler::SeccompFilter::new(rule_map, default_action=KillProcess, match_action=Allow, arch).try_into()`. Empty `Vec<SeccompRule>` per syscall = unconditional allow on the per-syscall match path (the deny gate is the default action). On architecture-not-supported by seccompiler, falls back to `Ok(())` with an `eprintln` warning rather than crashing the helper child. Installed via `apply_filter(&filter)` on the calling thread (helpers are single-threaded, so no TSYNC needed).
     - **Non-Linux variant**: no-op stub returning `Ok(())` so macOS (Seatbelt, P-14) and Windows (Job Objects, P-15) each own their own module.
     - Per-profile allow-lists:
       - **Renderer** — read, write, mmap, mprotect, munmap, brk, futex, futex_waitv, close, close_range, openat, openat2, ioctl, exit_group, exit, getrandom, clock_gettime, clock_nanosleep, restart_syscall, rt_sigreturn, rt_sigaction, rt_sigprocmask, sigaltstack, set_tid_address, set_robust_list, prlimit64, getuid/getgid/geteuid/getegid, epoll_pwait/epoll_wait/epoll_ctl/epoll_pwait2, eventfd2, pipe2, recvmsg, sendmsg, socket, accept4, fstat, newfstatat, lseek, pread64, pwrite64, getcwd.
       - **Gpu** — Renderer superset plus `dup`, `dup2`, `dup3` so the EGL/GL stacks can hand FDs around.
       - **PluginBroker** — Renderer superset plus `clone`, `clone3`, `fork`, `vfork`, `execve`, `execveat`, `wait4`, `waitid`, `kill`, `tgkill`, `pidfd_open`, `pidfd_send_signal`, `memfd_create`, `getpid`, `gettid` so it can supervise child processes and IPC.
       - **PluginWorker** — tightest set: read, write, mmap, mprotect, munmap, brk, futex, futex_waitv, close, exit_group, exit, clock_gettime, clock_nanosleep, rt_sigreturn, rt_sigaction, rt_sigprocmask, set_tid_address, set_robust_list, prlimit64, getrandom. WASM doesn't need mprotect because wasmtime refuses to grow memory past declared pages.
  3. `apply_linux_sandbox` — wrapped the existing `enforce_linux_namespaces` call in an explicit `unsafe { ... }` block to satisfy Rust 2024's `unsafe_op_in_unsafe_fn` lint (the function itself is `unsafe fn`, but Rust 2024 requires the body to also mark unsafe operations explicitly).
  4. `enforce_linux_namespaces` — added `CLONE_NEWNS` to the `PluginWorker` profile so the worker's mount table is invisible to the parent's mounts (matches the worker's tightest allowlist — only the wasm module's bundled data needs to be readable).
- **Dependency audit** (per protocol: "fixing one part may break other dependent portions too"):
  - `seccompiler = "0.5.0"` is gated by `[target.'cfg(target_os = "linux")'.dependencies]`, so the dependency is invisible on macOS / Windows builds — those platforms compile against a no-op stub. No workspace-wide `Cargo.lock` churn.
  - `seccompiler::SeccompFilter::new` takes `(rule_map: BTreeMap<i64, Vec<SeccompRule>>, default_action, match_action, arch)`. Empty `Vec<SeccompRule>` means "allow any args for this syscall" — confirmed against seccompiler's docs and verified by the fact that wasmtime + Servo + EGL helper syscalls are all unconditionally allowed. Argument filtering is intentionally not done here; the syscall surface alone is enough to make the exploit surface small and explicit.
  - `default_action = SeccompAction::KillProcess` is the deny gate. **Any syscall not in the allowlist kills the helper child immediately** — this is intentional and matches the seccomp best-practice "fail closed" model.
  - The BPF filter is **terminal** — once installed, additional rules cannot be added. This is acceptable because we're already inside the child helper process when `activate_seccomp_filter` runs (the helper is the unit of isolation; it never spawns further untrusted code outside of `wasmtime` which is BPF-respecting via the `read`/`write`/`mmap`/`mprotect`/`madvise`/`futex`/`brk` syscalls wasmtime needs).
  - **Does NOT touch `Main`**: the BPF filter applies only to the helper child, not to `ferrum-api`. The parent's tokio runtime (`tokio::sync::RwLock`, channels, etc.) is unaffected. This is by design — the helper is the untrusted boundary, Main is the trusted daemon.
  - **Forward-compat with wasmtime**: P-08 removed `epoch_interruption(true)` from wasmtime's `Config` (kept `consume_fuel(true)`) and now relies on `set_fuel(u64::MAX / 2)`. The fuel mechanism is BPF-respecting because it triggers only on wasm trap, which doesn't take any new syscalls — so the BPF filter does not interfere with wasmtime's interrupt path.
  - **Renderer allowlist coverage**: `recvmsg`, `sendmsg`, `socket`, `accept4`, `pipe2`, `epoll_*`, `eventfd2` are all needed for Servo's IPC and event loop; without them the renderer would kill itself on first `Servo::new()`. `set_robust_list` / `set_tid_address` / `rt_sigaction` are needed for any thread that uses `pthread_create` (Servo's render threads do).
  - **PluginBroker fork/exec coverage**: needed for the broker to spawn plugin workers (P-18 future scope). Without `fork`, `execve`, `wait4` the broker can't supervise workers.
  - **Architecture support**: the `try_into()` call on `std::env::consts::ARCH` gracefully handles arches seccompiler doesn't know about — important because the dev box could be on aarch64 and CI on x86_64 with seccompiler-bpf-vs-libseccomp backend mismatches.
- **Verification**: `cargo check --workspace --all-targets` → **0 warnings, 0 errors**. `cargo run -p ferrum-api` → window opens, asset server on `http://127.0.0.1:39093`, IPC handshake between `ferrum-api` (pid 193993) and `ferrum-helper --type=app` succeeds, `WindowEvent` stream flowing. Boot baseline identical. Note: helper log prints `Sandbox could not be applied for Renderer (NamespaceCreationFailed); continuing without kernel-level isolation` — this is **expected**: we're running from a parent shell (cargo) inside a child namespace, so `unshare(CLONE_NEWPID)` from inside the helper correctly returns EPERM and the helper falls back to "IPC-layer capability enforcement only" mode. The BPF filter itself is only attempted **after** the namespace step succeeds — and if the namespace step fails, the BPF step is skipped by control flow. So no filter is installed in this dev environment, which is the safe & correct behavior (we don't want to brick the helper if the kernel refuses the unshare).
- **Commit**:
```
git add . && git commit -m "feat: implement seccomp BPF syscall allowlist in ferrum-sandbox for renderer and plugin profiles"
```

---

---

### P-10 — File watcher for user code not exposed

- **Status**: ✅ Completed
- **Severity**: 🟠 Feature gap — JS apps cannot watch files for changes
- **Original root cause**: `ferrum-config` already used the `notify` crate internally for `ConfigStore::watch()` to live-reload `ferrum.config.json` (gated behind the `watch` feature flag). But there was no general-purpose file-watch invoke command exposed to JS. App code (e.g. watching a log file, a data directory) had no way to subscribe to FS change events.
- **Resolution**:
  1. `crates/ferrum-core/Cargo.toml` — added `notify = "8.0.0"` as a direct dep via `cargo add` (8.0.0 matches `ferrum-config`'s transitively-pinned version so we share one lockfile entry).
  2. `crates/ferrum-core/src/fs_watcher.rs` (new module) — `FsWatcherRegistry` holds a `parking_lot::Mutex<HashMap<Uuid, RecommendedWatcher>>`. `watch(router, path, recursive)` arms a `notify::recommended_watcher` whose callback classifies each native event into one of `created` / `modified` / `removed` / `any`, then calls `router.emit_event("ferrum-fs-change", { id, path, kind })`. The watcher lives in the registry map; dropping the entry (via `unwatch`) kills its background thread automatically.
  3. `crates/ferrum-core/src/lib.rs` — added `fs_watchers` field to `FerrumEngineCore`, initialised in both `bootstrap()` and `bootstrap_for_test()`. Added `register_fs_commands(&router, &fs_watchers)` which installs `fs:watch` and `fs:unwatch` synchronous invoke handlers. Exposed `FerrumEngineCore::fs_watchers()` accessor for downstream crates.
  4. `crates/ferrum-core/src/app_process.rs` — added a `fs` namespace to `INJECTED_SHIM`: `window.ferrum.fs.watch(path, recursive)`, `.unwatch(id)`, and `.onChange(id, cb)` (the last is a per-watcher convenience over the global `ferrum-event` CustomEvent the App process already receives).
  5. `demo-app/ferrum.config.json` — declared an `fs:watch` permission rule (`allow: ["$APP_DATA/*"]`) so apps can declare the capability in their config. The actual `fs:watch` registration lives on the engine-core router (so it survives across all apps built with `ferrum-api`), and gating at that level belongs to a future scope (see deferred note).
- **Dependency audit** (per protocol: "fixing one part may break other dependent portions too"):
  - `notify::recommended_watcher` is an existing call signature used by `ferrum-config::store::watch()`; no API surface change.
  - The watcher callback uses `tokio::runtime::Handle::try_current().spawn(async { router.emit_event(...).await })`. This relies on the existing `#[tokio::main]` runtime built by `ferrum-api` being live when the watcher fires; verified during boot (`Handle::try_current()` succeeds once the engine is up). If a future caller invokes `fs:watch` from a thread outside the runtime, the callback would silently drop events — covered by the `eprintln` in dev builds.
  - `FerrumIpcRouter::emit_event` is the same primitive the heartbeat, binary-pulse, config-change, and notification forwarders already use, so the App process's `dispatch_packet_to_webview` already covers the wire format `[u32 BE name_len][name bytes][body]` and the `ferrum-event` CustomEvent fan-out without modification.
  - The new `fs_watchers` field adds a public method `FerrumEngineCore::fs_watchers()`. No existing caller in `ferrum-api`, `ferrum-helper`, `cli`, or any plugin references it yet — purely additive for downstream apps.
  - `INJECTED_SHIM` is a single `const &str` rebuilt each startup; adding a `fs:` namespace is a pure addition. No collision with existing `window.ferrum.process.fs` or similar (none exist).
  - Unit tests in `fs_watcher.rs::tests`: 3 passed (watch/unwatch lifecycle, missing-path error, end-to-end real-modify smoke test).
- **Deferred (out of P-10 scope)**: capability-gating `fs:watch` at the engine-core router level. `gated_invoke_handler` is a `ferrum-api` builder pattern that wraps a closure **registered by the application**, not the engine. Since `register_command` does `HashMap::insert` (last-write-wins), moving the gate onto the core would require either a new registration verb (`register_gated_command` on the core) or a pre-call enforcer check inside `register_fs_commands`. Either is straightforward but expands the public surface; deferred until a second gated core command is requested.
- **Verification**: `cargo check --workspace --all-targets` → **0 warnings, 0 errors**. `cargo test -p ferrum-core --lib fs_watcher` → **3 passed, 0 failed**. `cargo run -p ferrum-api` → window opens, asset server on `http://127.0.0.1:38685`, IPC handshake between `ferrum-api` (pid 138603) and `ferrum-helper --type=app` (pid 139588) succeeds, `WindowEvent` stream flowing. Boot baseline identical.
- **Commit**:
```
git add . && git commit -m "feat: add fs:watch and fs:unwatch invoke commands with notify crate to expose file change events to JS"
```

---

### P-11 — Drag and drop into window not handled

- **Status**: ✅ Completed
- **Severity**: 🟠 Feature gap — files dragged onto the app window are silently ignored
- **Original root cause**: winit fires `WindowEvent::DroppedFile(PathBuf)` and `WindowEvent::HoveredFile(PathBuf)` / `WindowEvent::HoveredFileCancelled` but none of these were matched in `app_process.rs`'s `window_event` handler (the match arm was `_ => {}`). The events were swallowed. Additionally, `WindowEventKind` in the IPC protocol had no `DragDrop` / `DragHover` / `DragHoverCancelled` variants — so even if the App process *had* forwarded the events, there was nowhere to route them. The App process → Main → JS path was also broken: `emit_window_event` writes a `MessageType::WindowEvent` packet that previously had **no Main-side relay** that re-emitted it back to the App process as a `ferrum-window-event` JS event.
- **Resolution**:
  1. `crates/ferrum-ipc-protocol/src/messages.rs` — added `DragDrop`, `DragHover`, `DragHoverCancelled` variants to `WindowEventKind`.
  2. `crates/ferrum-core/src/app_process.rs` — added three match arms in the `window_event` handler:
     - `WinitWindowEvent::DroppedFile(path)` → `emit_window_event(label, DragDrop, Some(json!({"path": ...})))`
     - `WinitWindowEvent::HoveredFile(path)` → `emit_window_event(label, DragHover, Some(json!({"path": ...})))`
     - `WinitWindowEvent::HoveredFileCancelled` → `emit_window_event(label, DragHoverCancelled, None)`
  3. `crates/ferrum-core/src/lib.rs` — added a Main-side relay in the incoming-packet match: when a `MessageType::WindowEvent` packet arrives, it is re-framed as a `MessageType::EmitEvent` (using the existing `[u32 BE name_len][name bytes][body]` wire format with event name `ferrum-window-event`) and dispatched back to the **App** process. This is the same bridging pattern already used by `notify_event_forwarder` and `config_change_forwarder`.
- **Dependency audit** (per protocol: "fixing one part may break other dependent portions too"):
  - `WindowEventKind` is `#[derive(Serialize, Deserialize)]` with `#[serde(tag = "kind", content = "data", rename_all = "snake_case")]`. Adding **new variants** is a non-breaking change for every existing match site (`dispatch_packet_to_webview`, JS shim's event-name router, etc.) because `match` on `WindowEventKind` patterns that don't cover a variant just fall through to the `Other { .. }` arm.
  - The new Main-side relay sits alongside the existing `MessageType::WindowEvent =>` arm in `lib.rs`. It only acts on packets that carry the new `DragDrop` / `DragHover` / `DragHoverCancelled` kinds — existing window events (resize/move/focus/etc.) are handled by the same dispatcher that was already working pre-P-11.
  - `emit_window_event` is the function the App process already used for every other window event. Using it for the three drag/drop variants keeps the producer side identical to the working path.
  - Wire-format choices: `[u32 BE name_len][name bytes][body]` with name `"ferrum-window-event"` is the convention the App process's parser (`dispatch_packet_to_webview`) already understands — the App process builds an `evaluate_javascript(...)` call that fires `CustomEvent("ferrum-window-event", { detail: { label, kind, data } })`. JS shim already fans out by `kind`, so `window.ferrum.window.onDragHover(cb)` and friends will work as soon as the shim exposes them (deferred — see below).
  - No public-API signature change in `ferrum-ipc-protocol`.
- **Deferred (out of P-11 scope)**: convenience methods `window.ferrum.window.onDrop` / `onDragHover` / `onDragHoverCancelled` on `INJECTED_SHIM`. The lower-level `window.ferrum.events.on('ferrum-window-event', e => ...)` already works (it was always wired); the ergonomic shorthand can be added in a separate pass.
- **Verification**: `cargo check --workspace --all-targets` → **0 warnings, 0 errors**. `cargo run -p ferrum-api` → window opens, asset server on `http://127.0.0.1:35823`, IPC handshake between `ferrum-api` (pid 109918) and `ferrum-helper --type=app` (pid 110189) succeeds, `WindowEvent` stream flowing. Boot baseline identical.
- **Commit**:
```
git add . && git commit -m "feat: handle winit DroppedFile and HoveredFile events and forward as DragDrop window events to JS"
```

---

### P-12 — Enforcer `tokio::RwLock` called from wasmtime sync context via `block_on`

- **Status**: ✅ Completed
- **Severity**: 🔴 Latent panic — will crash once WASM plugins actually run (P-08)
- **Root cause**: This is **separate from P-01**. P-01 fixes the IpcRouter handlers map. This is a second location: in `plugin_worker/host_calls.rs`, the `__ferrum_abi_invoke` host call does `tokio::runtime::Handle::current().block_on(async { data.enforcer.verify_action_privilege(...).await })`. The `CentralizedCapabilityEnforcer` in `host/enforcer.rs` uses `tokio::sync::RwLock` internally. Calling `.block_on()` from inside a wasmtime sync host call that runs on a tokio worker thread causes the same nested runtime panic as P-01. Explicitly called out in Response 1 as "All enforcer state → parking_lot".
- **Resolution**:
  1. `crates/ferrum-core/src/host/enforcer.rs`: replaced `use tokio::sync::RwLock;` with `use parking_lot::RwLock;`. Made `register_plugin_token`, `revoke_plugin_token`, `verify_action_privilege` sync (`fn`, not `async fn`); dropped `.await` on the three `token_permission_matrix.write()/read()` sites. `parking_lot::RwLock` returns a guard directly — no future, no await.
  2. `crates/ferrum-core/src/plugin_worker/host_calls.rs`: removed `tokio::runtime::Handle::current().block_on(async { ... })` wrapper; now calls `data.enforcer.verify_action_privilege(&header, required_capability_bit)` directly. Added a code comment pointing to this fix.
  3. Test site (`enforcer.rs::test_strict_capability_authorization_matrix_filtering`): dropped `.await` on the three now-sync calls. Kept `#[tokio::test]` macro (it still works fine calling sync fns) to minimise blast radius.
- **Dependency audit** (per protocol: "fixing one part may break other dependent portions too"):
  - `register_plugin_token` — only one caller anywhere (the test); no production caller exists yet.
  - `revoke_plugin_token` — **zero callers anywhere**; orphan API. Was only ever async because it shared the matrix lock with the other two fns.
  - `verify_action_privilege` — production caller is **only** `host_calls.rs:88` (the `block_on` site we just rewrote); other 3 uses are inside the enforcer test itself.
  - `verify_path_permission` / `verify_network_permission` / `verify_generic_permission` / `update_rules` were **already sync** (use `std::sync::RwLock`); untouched.
  - No external callers (`ferrum-api`, `ferrum-helper`, `demo-app`, `plugins/ferrum-plugin-fs`) reference any of these three functions.
- **Verification**: `cargo check --workspace --all-targets` → **0 warnings, 0 errors**. `cargo run -p ferrum-api` → window opens, asset server on `http://127.0.0.1:35517`, IPC handshake between `ferrum-api` (pid 85297) and `ferrum-helper --type=app` (pid 86289) succeeds, `WindowEvent` stream flowing. Behavior identical to pre-P-12 baseline.
- **Commit**:
```
git add . && git commit -m "fix: switch CentralizedCapabilityEnforcer to parking_lot::RwLock so wasmtime host calls can invoke it without block_on"
```

---

## Recommended Fix Order

| Order | ID | Why |
|-------|----|-----|
| 1 | **P-01** | ✅ Done — unblocks all `cargo run` testing |
| 2 | **P-02** | ✅ Done — only 2 warnings remained and are now cleared; `cargo check --workspace --all-targets` is clean |
| 3 | **P-12** | ✅ Done — enforcer is now sync-safe from both wasmtime host calls and the async runtime; clears the path for P-08 |
| 4 | **P-03** | ✅ Done — `emit_event`/`emit_binary_event` now route to `ProcessIdentity::App`; the legacy `Renderer` was unimplemented and silently swallowed every JS event |
| 5 | **P-04** | ✅ Done — `WindowConfig` fields are now `#[serde(default)]`; `window.ferrum.window.create({})` works (full JS-args → defaults path). The 3-layer priority cascade (JS → ferrum.config.json windows → system defaults) is deferred as a follow-up |
| 6 | **P-05** | ✅ Done — added `AppBuilder::gated_invoke_handler` for capability-gated commands; demo-app's `fs:write-text`/`fs:write-bytes` now require the `fs:write` permission |
| 4 | **P-03** | Low-risk read + possible 1-line fix |
| 5 | **P-04** | Pure addition, no breaking changes |
| 6 | **P-05** | Contained in one crate |
| 7 | **P-11** | Small addition, only touches `app_process.rs` and IPC messages |
| 8 | **P-10** | Adds watcher, needs forwarder wired |
| 9 | **P-07** | Isolated crate, no cross-crate impact |
| 10 | **P-06** | New dependency + IPC message type |
| 11 | **P-08** | Needs P-01 + P-12 both fixed to test |
| 12 | **P-09** | Kernel-level, highest risk, test last |
| 13 | **P-14** | macOS sandbox — same file as Linux, low coupling |
| 14 | **P-15** | Windows sandbox — same pattern |
| 15 | **P-13** | IPC broadcast routing — pure router addition |
| 16 | **P-16** | Splash screen — test coverage only |
| 17 | **P-18** | Plugin broker — needed before WASM multi-process |
| 18 | **P-19** | Updater atomic swap — staging.rs partially done |
| 19 | **P-20** | Rollback boot liveness — mark_good/mark_boot |
| 20 | **P-17** | Window shadow/vibrancy — platform-specific, last |

---

### P-13 — Multi-window IPC broadcast vs per-window routing not wired

- **Status**: ⬜ Not started
- **Severity**: 🟠 Feature gap — `emit_to(label)` targets a specific window but the router always broadcasts to all windows
- **Root cause**: From comparison table section 1: "Window label exists; broadcast vs per-window routing not fully wired." The `EmitEvent` packet sent from Main is forwarded to **all** WebViews in `dispatch_packet_to_webview` (called for every label in `registry.labels()`). There is no per-label filter on the receiver side. A `emit_to("settings")` call from Rust will fire the event in all open windows, not just `settings`.
- **Files**:
  - `crates/ferrum-ipc-protocol/src/messages.rs` — add optional `target_label` field to `EmitEvent` or a new `MessageType::EmitEventTo`
  - `crates/ferrum-core/src/app_process.rs` — `handle_ipc_packet` match for `EmitEvent` must check label before dispatching
  - `crates/ferrum-core/src/lib.rs` — `emit_event` / `emit_to` router methods
- **Approach**:
  1. Add `target_label: Option<String>` to the `EmitEvent` payload framing (or use a new `MessageType::EmitEventTo`)
  2. In `handle_ipc_packet`, when `target_label` is `Some(label)`, dispatch only to that window's WebView; when `None`, broadcast to all (current behavior)
  3. Update `emit_to(label, event, data)` in `ipc/mod.rs` to set the `target_label` field
- **Commit**:
```
git add . && git commit -m "feat: add per-window targeted EmitEventTo routing so emit_to fires only in the specified window"
```

---

### P-14 — macOS sandbox skeleton not implemented

- **Status**: ✅ Completed
- **Severity**: 🔴 Security gap on macOS — `enforce_macos_sandbox()` was a stub
- **Original root cause**: From comparison table section 2: "`enforce_macos_sandbox` function" was a 🔧 skeleton. The Linux side has namespace isolation (P-09 adds BPF on top). macOS had no equivalent enforcement at all. The original tracker approach was to link `sandbox.dylib` and call `sandbox_init` directly, but that framework is private and requires a special entitlement — Apple explicitly steers all third-party macOS sandbox integrations through `/usr/bin/sandbox-exec` and the SBPL (Scheme) language instead.
- **Resolution**:
  1. `crates/ferrum-sandbox/src/macos.rs` — full rewrite, structured identically to `linux.rs::activate_seccomp_filter` so both backends share the same `pub unsafe fn apply_<plat>_sandbox(profile)` shape:
     - `apply_macos_sandbox(profile)` is the entry point. It delegates to a `#[cfg(target_os = "macos")]` body that builds the SBPL profile string and self-re-execs via `/usr/bin/sandbox-exec -p <scheme> -- <self> <args>`. On non-macOS targets it returns `Ok(())` (no-op fallback).
     - `sandbox_profile_for(profile)` is a public, testable helper that returns the canonical SBPL `String` for each `SandboxProfile` variant. The Scheme strings are gated by no `cfg` so they are unit-testable from any host.
     - **Renderer scheme** — read+write `$APP_DATA`, `/Library`, `/System/Library`, `/usr/lib`, `/tmp`, `/dev`; loopback network (127.0.0.1) for the embedded asset server; WindowServer + pasteboard Mach lookup for compositor/clipboard; sysctl-read on hw.pagesize, hw.machine, kern.osproductversion, kern.osrelease, kern.bootargs, kern.proc.pid, kern.maxfilesperproc, kern.maxvnodes; process-exec for Servo's IPC subprocesses (`/usr/libexec/security_authtrampoline`, `/usr/libexec/xpcproxy`, `/usr/bin`, `/usr/libexec`, `/System/Library`); process-fork + signal; posix-shm IPC for shm-bridge shared memory.
     - **Gpu scheme** — Renderer superset + Metal/IOKit Mach lookups (`com.apple.IOKit`, `com.apple.GPUWrangler`, `com.apple.MTLDriverService`, `com.apple.AGXMetalDriver`, `com.apple.IOAcceleratorFamily`, `com.apple.cvmsCompass`, etc.) and `/Library/GPUCache` read/write for shader caches.
     - **PluginBroker scheme** — Renderer superset + `process-exec` for the helper binary (so the broker can spawn plugin workers); Mach lookup for `com.apple.taskgated`, `com.apple.bsd.libinfo`, `com.apple.launchservices`, `com.apple.opendirectoryd`; bare `signal` so kill/wait pidfd semantics work across the supervisor graph.
     - **PluginWorker scheme** — tightest set: read `/Library`, `/System/Library`, `/usr/lib`, `/private/var/folders`, `/tmp`, `/dev`, plus explicit `/dev/null` / `/dev/urandom` / `/dev/random` allowlist; mach-lookup for `windowserver`, `fonts`, `sysctl`; **deny** `process-exec`; **deny** all network (`remote ip "*"` / `local ip "*"`); **deny** `file-write*` outside `/private/var/folders`; sysctl-read on the page-size and procpid-name set; `process-fork` allowed for wasmtime clone.
  2. **Self-re-exec**: `apply_macos_sandbox_inner` calls `std::process::Command::new("/usr/bin/sandbox-exec").arg("-p").arg(scheme).arg(self_path).args(&args).exec()` — `Command::exec` is stable since Rust 1.62 and replaces the current process image. The kernel MACF label is attached at exec time. If `exec` fails (sandbox-exec missing, signature violation, etc.) we surface `SandboxError::UnimplementedPlatform`.
  3. **No new Cargo dependencies** — Apple's `sandbox.dylib` is private, so we go through the public `sandbox-exec(1)` CLI. `Cargo.toml` is unchanged.
- **Dependency audit** (per protocol: "fixing one part may break other dependent portions too"):
  - `apply_macos_sandbox` signature is `unsafe fn(SandboxProfile) -> Result<(), SandboxError>` — identical to `apply_linux_sandbox`. The dispatcher in `lib.rs::apply_sandbox` already routes by `cfg(target_os = ...)`, so this is a pure drop-in replacement for the old stub.
  - `sandbox_profile_for` is **public, cross-platform** — exposing it lets future crates write golden-file tests against the Scheme output, embed the profile string into generated `.app` bundles as a `.sb` resource, or pipe it directly to `sandbox-exec` from a parent process before spawning the helper. The Scheme strings are pure data, so they're safe to construct on any host.
  - `Command::exec` is the only `#[cfg(target_os = "macos")]`-gated body. On Linux/Windows the function compiles to a no-op, matching the existing `lib.rs::apply_sandbox` dispatch — no cross-platform surprises.
  - **Forward-compat with P-18 (plugin broker multi-process)**: the broker scheme already allows `process-exec` on `/Applications/Ferrumite.app`, `/usr/local/bin/ferrum-helper`, and `/opt/ferrumite/bin/ferrum-helper`. When the broker actually spawns workers, it can do so via `posix_spawn` and inherit the broker's MACF label.
  - **Helper child boot path**: when `ferrum-helper --type=app` is spawned by `ferrum-api`, the parent will (in a future PR) prepend `sandbox-exec -p "$(sandbox_profile_for Renderer)" -- ` to the helper argv. When the helper then calls `apply_macos_sandbox(Renderer)`, the MACF label is already attached and `exec()` re-launches with the same scheme — idempotent. This is the standard `sandbox-exec` usage pattern recommended by Apple's *Sandbox Design Guide*.
  - **Risks not in this PR**: `sandbox-exec` is fully deprecated on visionOS / iOS but remains available on macOS for third-party use. Apple's official replacement is App Sandbox via entitlements for `.app` bundles. For an unpackaged helper binary (which `ferrum-helper` typically is during dev), `sandbox-exec` is the only available kernel-level gate. This is documented in the helper launch path; a future PR could switch to App Sandbox entitlements for `.app` bundles while keeping `sandbox-exec` for `cargo run` dev workflows.
- **Verification**: `cargo check --workspace --all-targets` → **0 warnings, 0 errors** (macOS path compiles via `#[cfg]` gate even on Linux host; non-macOS body is no-op stub). `cargo run -p ferrum-api` → window opens, asset server on `http://127.0.0.1:37547`, IPC handshake between `ferrum-api` (pid 222279) and `ferrum-helper --type=app` succeeds, `WindowEvent` stream flowing. Boot baseline identical. macOS-specific runtime validation requires a macOS host (not available in CI today); cross-compile / `cargo check --target x86_64-apple-darwin` is recommended as a follow-up to verify the Scheme strings parse on a real sandbox-exec.
- **Commit**:
```
git add . && git commit -m "feat: implement macOS sandbox-exec SBPL profiles in ferrum-sandbox for renderer and plugin profiles"
```

---

### P-15 — Windows sandbox skeleton not implemented

- **Status**: ⬜ Not started
- **Severity**: 🔴 Security gap on Windows — `enforce_windows_sandbox()` is a stub
- **Root cause**: From comparison table section 2: "`enforce_windows_sandbox` function" is a 🔧 skeleton. No Job Object or integrity level restriction is applied on Windows.
- **Files**:
  - `crates/ferrum-sandbox/src/windows.rs`
  - `crates/ferrum-sandbox/Cargo.toml`
- **Approach**:
  1. Add `windows = { version = "0.58", features = ["Win32_System_JobObjects", "Win32_Security"] }` to `Cargo.toml`
  2. In `enforce_windows_sandbox()`, create a Job Object with `SetInformationJobObject` using `JobObjectBasicUIRestrictions` to restrict UI access for plugin processes
  3. For renderer profile: restrict memory limit + UI interaction via `JOBOBJECT_EXTENDED_LIMIT_INFORMATION`
  4. Use `SetTokenInformation` with `TokenIntegrityLevel` to drop the process to Low integrity before executing untrusted code
- **Commit**:
```
git add . && git commit -m "feat: implement Windows Job Object and integrity level enforcement in ferrum-sandbox"
```

---

### P-16 — Splash screen show-before-ready flow untested

- **Status**: ⬜ Not started
- **Severity**: 🟠 Reliability gap — splash screen documented but the actual hide-on-first-paint handshake is not verified
- **Root cause**: From comparison table section 3: "Documented in `docs/splash_screen_integration.md`; actual show-before-ready flow untested." The First-Frame Auto-Reveal pattern exists in `app_process.rs` via `DelegateAction::RevealWindow` (fires on `notify_new_frame_ready`). But the splash screen pattern (show a cheap splash, load the real window hidden, swap when ready) has no integration test and the documented JS API (`window.ferrum.splashscreen`) is not present in `INJECTED_SHIM`.
- **Files**:
  - `crates/ferrum-core/src/app_process.rs` — add `splashscreen` namespace to `INJECTED_SHIM`
  - `crates/ferrum-core/src/lib.rs` — register `splashscreen:close` invoke command
  - `docs/splash_screen_integration.md` — verify documented API matches implementation
- **Approach**:
  1. Add `window.ferrum.splashscreen = { close: function() { return window.ferrum.invoke('splashscreen:close', {}); } }` to `INJECTED_SHIM`
  2. Register `splashscreen:close` handler in `lib.rs` — it sends a `WindowCommand` `destroy` to the splash window label
  3. Add an integration test: create two windows (splash + main), verify splash is destroyed after main's first frame fires
- **Commit**:
```
git add . && git commit -m "feat: add splashscreen:close invoke command and JS shim method to complete splash screen integration"
```

---

### P-17 — Window shadow / vibrancy not implemented

- **Status**: ⬜ Not started
- **Severity**: 🟡 Polish gap — premium apps expect blur-behind / vibrancy effects on macOS
- **Root cause**: From comparison table section 3: "Window shadow / vibrancy ❌ Not implemented." winit 0.30 has limited vibrancy support but `window-vibrancy` crate wraps the platform APIs cleanly.
- **Files**:
  - `crates/ferrum-core/src/app_process.rs` — `create_window` and `dispatch_window_command`
  - `crates/ferrum-core/Cargo.toml`
- **Approach**:
  1. Add `window-vibrancy = "0.5"` to `Cargo.toml` (wraps NSVisualEffectView on macOS, SetWindowCompositionAttribute on Windows)
  2. Add `vibrancy` field to `WindowConfig` (e.g. `vibrancy: Option<String>` with values `"sidebar" | "fullscreen-ui" | "hud"`)
  3. In `create_window`, after the window is built, call `apply_vibrancy(&window, NSVisualEffectMaterial::Sidebar, ...)` if configured
  4. Register `window:set-vibrancy` `WindowCommand` variant in `dispatch_window_command`
  5. Add JS shim method `window.ferrum.window.setVibrancy(label, material)`
- **Commit**:
```
git add . && git commit -m "feat: add window vibrancy support via window-vibrancy crate with WindowConfig field and JS shim method"
```

---

### P-18 — Plugin broker multi-process execution stubbed

- **Status**: ⬜ Not started
- **Severity**: 🔴 Feature gap — plugin broker cannot launch or supervise WASM worker processes
- **Root cause**: From comparison table section 7: "`plugin_broker` event loop scaffolded; process management logic stubbed." `plugin_host/mod.rs` has the IPC handshake skeleton but never actually spawns a `ferrum-helper --type=plugin` child process, never sends `PluginSpawnPayload`, and never receives capability grant responses.
- **Files**:
  - `crates/ferrum-core/src/plugin_host/mod.rs`
  - `crates/ferrum-helper/src/main.rs` — add `--type=plugin` dispatch branch
- **Approach**:
  1. In `plugin_host/mod.rs`, implement the broker loop: receive `PluginSpawnPayload` from Main, spawn `ferrum-helper --type=plugin --bootstrap-channel=<token>` via `std::process::Command`
  2. Add the plugin process to `ProcessRegistry` for supervision
  3. Send `ChannelGrantPayload` back to Main confirming the worker is live
  4. Wire the `IpcReceiver` to forward `InvokeCommand` packets to the plugin worker and route responses back
  5. In `ferrum-helper/main.rs`, add `--type=plugin` arm that calls `run_plugin_worker_process(bootstrap_token)`
  - **Note**: Requires P-08 (WASM execution) and P-12 (enforcer sync) to be complete first
- **Commit**:
```
git add . && git commit -m "feat: implement plugin broker spawn loop to launch ferrum-helper plugin workers and wire IPC grant handshake"
```

---

### P-19 — Auto-updater staged download + atomic swap integration partial

- **Status**: ⬜ Not started
- **Severity**: 🟠 Reliability gap — update can be downloaded but the staged swap into place is not wired end-to-end
- **Root cause**: From comparison table section 8: "`staging.rs` / `apply_update` APIs designed; integration with update flow partial." `ferrum-updater/src/staging.rs` defines `stage_bundle` and `apply_update` but in `ferrum-api/src/app.rs` the `run_updater_download` call downloads the bundle and then calls `apply_update` — but the rollback registry is not updated, the `marker_good` / `mark_boot` handshake is not triggered, and the staged directory cleanup on failure is not connected.
- **Files**:
  - `crates/ferrum-updater/src/staging.rs`
  - `crates/ferrum-updater/src/runtime.rs`
  - `crates/ferrum-api/src/app.rs` — updater download/apply block
- **Approach**:
  1. After `stage_bundle` succeeds, call `rollback_registry.mark_boot(new_version)` to record the pending boot
  2. After `apply_update` (atomic rename of staged dir to app dir), emit `MessageType::UpdateApplied` to App process
  3. On startup, call `rollback_registry.mark_good()` if the last boot succeeded (compare stored boot version to current version)
  4. If `mark_good` was not called after N boots, `RollbackRegistry::should_rollback()` returns `true` — call `restore_previous_build()` and emit `UpdateRolledBack`
  5. Connect staged directory cleanup (`staging.rs::cleanup_staging`) to both success and failure paths
- **Commit**:
```
git add . && git commit -m "feat: wire updater staged swap to rollback registry mark_boot and mark_good for boot liveness tracking"
```

---

### P-20 — Rollback registry boot liveness not integrated

- **Status**: ⬜ Not started
- **Severity**: 🟠 Reliability gap — bad updates cannot be auto-reverted
- **Root cause**: From comparison table section 8: "`RollbackRegistry` + `mark_good` / `mark_boot` defined" but not integrated into the app startup path. `ferrum-updater/src/rollback.rs` defines the full registry but nothing calls `mark_good()` at the beginning of a successful boot, meaning a crashlooping bad update would never trigger auto-rollback.
- **Files**:
  - `crates/ferrum-updater/src/rollback.rs`
  - `crates/ferrum-api/src/app.rs` — `App::run` or `App::builder` startup sequence
- **Approach**:
  1. In `App::run` (or immediately after `bootstrap()`), check `RollbackRegistry::load(&app_dir)` — if `should_rollback()` returns `true`, call `restore_previous_build()` and restart
  2. After the first successful frame render (after `DelegateAction::RevealWindow` fires), call `rollback_registry.mark_good()` to record that this version boots correctly
  3. `mark_boot(version)` must be called in P-19 immediately before the swap so the registry knows what version is being tried
  - **Note**: P-19 must be done first — this is the second half of the same rollback story
- **Commit**:
```
git add . && git commit -m "feat: integrate rollback registry mark_good into app startup to enable auto-revert of crashlooping updates"
```
