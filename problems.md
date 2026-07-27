# problems.md — everything blocking Ferrumite from competing with Tauri v2 and Electron

> Ground rule for this audit: **assume Servo's rendering engine is as capable as
> Chromium.** Every finding below is therefore about the framework *around* the
> renderer — the host runtime, IPC, capability/permission enforcement, OS
> integration, packaging, updater, sandbox, and the two-sided Rust↔JS API — not
> about layout/CSS/JS engine maturity.
>
> Severity legend:
> - **P0 — Blocker.** The advertised feature does not work, is unsafe (memory
>   safety / security), or silently loses data. Ships broken.
> - **P1 — Major gap.** A headline Tauri/Electron capability is missing or
>   half-wired; or a production-grade rule in `boot.md` is violated on a
>   runtime-reachable path.
> - **P2 — Competitiveness gap.** Works, but is behind competitors or fragile.
> - **P3 — Polish.** Cleanup, docs, dead code, minor ergonomics.
>
> Each item cites `crate/file.rs:line` where known. Fixes must respect the
> **bun-only** rule and the **no-panic / no-dead-code** standard.

---

## 0. Cross-cutting themes (read first)

1. **The "two-sided typed contract" is largely fictional.** ~90 of ~120
   channels in `builtin_channels.rs` have no `register_command`; the drift
   analyser derives "truth" from the same static table it checks; and the JS
   `shim.js invoke()` never resolves its promises. The contract *looks*
   enforced but end-to-end it is not.
2. **The capability/permission system does not actually gate anything in
   production.** Tokens are unwired, capability bits are hardcoded, host calls
   return mock success, and the enforcer treats `*:all` as grant-everything.
   This is the single biggest security story and it is not real yet.
3. **WASM plugin isolation is effectively off.** Unlimited fuel, no epoch
   ticker, sandbox disabled, `/tmp` mounted with full permissions. "Sandboxed
   WASM plugins" is not yet true.
4. **Per-OS process sandboxing is non-functional on macOS/Windows and
   privileged-only on Linux.** The security posture competitors ship by default
   is absent.
5. **The auto-updater is not safe to ship.** Signature covers only part of the
   manifest, the artifact bytes themselves are never signature-verified, and the
   crash-rollback handshake never persists pending state.
6. **The demo-app is a non-functional mockup.** Its UI calls tray/shm/process/
   clipboard APIs that the shim and host do not implement — every button hangs
   or throws. `boot.md` says treat it as a real, building app.
7. **Production-grade violations are pervasive:** runtime `unwrap()/expect()/
   unreachable!()`, stray `println!/eprintln!`, non-atomic writes that lose user
   data on crash, and dead code — all explicitly forbidden by `boot.md §1`.
8. **`table.md` referenced by `boot.md §4` does not exist** at repo root — the
   completeness-audit doc is stale/missing.

---

## 1. Renderer host & window (ferrum-core: app_process, protocol, window, menu, fs_watcher, glob; ferrum-helper)

### P0
- **Keyboard input drops all modifiers, most named keys, and IME.**
  `app_process.rs:~1808` — the winit keyboard handler forwards only bare
  character input. Ctrl/Cmd/Alt/Shift combos, arrow/function/named keys, and CJK
  IME composition never reach the page. Text editing, keyboard shortcuts, and
  non-Latin input are broken. This alone makes any real app unusable.
- **Custom-protocol interception blocks the UI thread on a synchronous localhost
  HTTP fetch, spinning up a fresh Tokio runtime per resource.**
  `app_process.rs:~2423` — every `ferrum://` / asset request stalls the event
  loop. Under Chromium-class page weight this is a hard stall on every subresource.
- **`glob.rs:29 Regex::new(...).unwrap()` on a security allow-list pattern.** A
  malformed glob in `ferrum.config.json` panics the host at request time — a
  runtime-reachable panic on the security path.

### P1
- **Navigation (back/forward/reload) is faked by injecting `window.history`
  JS** (`app_process.rs:~1160`) instead of driving Servo's session history — no
  real navigation semantics, no load events.
- **Linux native menus are a no-op** (`menu.rs:~129`). App menu / menu bar does
  not exist on Linux.
- **`fs:watch` likely delivers no events**: the notify callback dispatches onto
  an ambient Tokio runtime that is absent on notify's own thread
  (`fs_watcher.rs:~121`), so watch events are dropped.
- **Window-create failure can hang the requesting promise** — no error path back
  to the caller when window construction fails.

### P2
- Protocol version is incoherent: wire header says `1`, `version.rs` says `0.2`.
- No windowing features beyond a single primary window (see §3 WindowBuilder).

---

## 2. IPC, plugin host/worker, shared memory (ferrum-core: ipc, host/*, plugin worker; ferrum-ipc-protocol; ferrum-shm / ferrum-shm-bridge)

### P0 — capability system is not real end-to-end
- **`register_plugin_token` is never wired in production** — the cross-process
  capability token is never installed, so verification has nothing to check
  against.
- **`host_calls.rs:~90` hardcodes `required_capability_bit = 1 << 0`** for every
  host call — all calls are checked against the same single bit regardless of
  what they actually do.
- **`host_calls.rs:~103` returns a FAKE mock success** instead of performing the
  host operation — plugin host calls do not do what they claim.
- **`permission_id_to_bit` (host/config.rs) maps only 4 identifiers** — the rich
  permission set in `ferrum.config.json` collapses to 4 bits.
- **Enforcer treats `window:all` (and `*:all`) as a grant-everything wildcard
  (mask 255)** — a wildcard rule silently grants every capability.

### P0 — WASM isolation effectively disabled
- `mod.rs:~205` sets fuel to `u64::MAX / 2` (effectively unbounded compute).
- Epoch interruption is enabled (`:~143`) but **no epoch ticker thread exists**,
  so the interrupt never fires.
- `apply_sandbox` is **commented out** (`:~134`).
- WASI mounts `/tmp` with `DirPerms::all | FilePerms::all` — full read/write to a
  shared world-writable directory.

### P0 — memory-safety / UB in the transport
- **`codec.rs:~27` `assume_init` of a `repr(C)` header containing a `repr(u16)`
  enum, from untrusted bytes** — an out-of-range discriminant is instant UB.
- **`shm/lib.rs:~133` `as_mut_slice(&self) -> &mut [u8]`** hands out a mutable
  slice from `&self`, and the type carries **unconditional `Send`/`Sync`** — a
  data-race API by construction.
- **`shm attach` computes `len() - 1`** and can underflow (`:~84`).
- **`registry.rs` frees/unlinks a segment while attachers are still live** —
  use-after-free across processes.

### P1
- **Dropped futures: `let _ = ...emit_event()/dispatch_packet()` without
  `.await`** at multiple sites (`ipc/mod.rs`, `lib.rs:~1193/1236/2639/2726/2903`)
  — events, process stdout chunks, notifications, and deep-link deliveries are
  silently never sent.
- Pervasive `lock().unwrap()`, `build().unwrap()`, and `unreachable!()` on
  runtime paths.

---

## 3. Public host API surface & bridge contract (ferrum-api: app, asset_server, builtin_channels, window, macros; ferrum-bridge-contract)

### P0
- **`shim.js invoke()` never resolves.** It stores `{resolve, reject}` in
  `__ferrum_callbacks[id]` but nothing ever calls them (`shim.js:11-21`) — every
  `await window.ferrum.invoke(...)` hangs forever. The entire JS→host call path
  is non-functional as shipped.
- **~90 of ~120 `builtin_channels.rs` channels have no `register_command`.** The
  channel names exist but no handler is bound — calling them cannot work.
- **`asset_server.rs`: unauthenticated fall-through when the token is empty**
  (`:~107`); token also accepted in the URL **query string** (`:~137`, leaks via
  logs/referrer); token comparison is **not constant-time** (`:~131/155`); weak
  path-traversal defense.

### P1
- **Bridge-contract analyser cannot see the truth it claims to check**: it
  doesn't parse loop/variable-registered `window:*` commands nor
  `#[ferrum::command]` functions, and derives its "expected" set from the same
  static table it validates — so drift between real handlers and the shim passes
  undetected.
- **`asset_server.rs` `.expect()` on bind/serve** (`:~243/290`) — a port
  conflict panics the host instead of erroring.
- **A fresh Tokio runtime is built per IPC dispatch inside `std::thread::spawn` +
  `expect`** (`app.rs:~413/1240`) — pathological overhead and a runtime-reachable
  panic per call.
- **`unsafe set_var` races config**; **global shortcuts never reach the OS** (the
  field is `#[allow(dead_code)]`); **`#[ferrum::command]` rejects async and has
  no State/AppHandle/Window injection** (Tauri's core ergonomic); **the `plugin`
  macro is an empty no-op**.
- **`WindowBuilder` exposes only label/title/inner_size/resizable** — no
  position, min/max size, fullscreen, decorations, always-on-top, icon, focus,
  multi-window handles. Tauri/Electron expose dozens.
- **`FerrumError` has only 4 stringly-typed variants**; `ipc.rs` is dead
  scaffolding.

### P2
- No Range/compression/cache headers on the asset server; empty-CSP-by-default;
  `*.ferrum.app` custom-domain proxy has no backing handler.

---

## 4. JS / TS public API (packages/api, shim.js, test_drift.js, ferrum.config.json)

### P0
- **`invoke()` promises never settle** (same root cause as §3) — nothing calls
  the stored resolve/reject.
- **`test_drift.js` runs under Node/CJS against a stale `dist/`** — a direct
  bun-only-rule violation, and it compares command *names only*, so real field
  drift (`initialDirectory` ↔ `initialDir`) and the `plugin.invoke` dotted-channel
  outlier pass silently.

### P1
- `core.ts` types the transport as `any` and the command name as bare `string`
  — no compile-time contract on the JS side.
- No `path` module; no first-class `event` module (`once`/`emitTo`/typed
  `Event<T>`/`UnlistenFn` all missing); `http`, `security`, `splashscreen` are
  one-line stubs; no `WebviewWindow` handle / `getByLabel` / `getCurrent`.
- Errors modeled as resolved `{err}` unions rather than promise rejections —
  breaks idiomatic `try/await`.
- Pervasive `Promise<unknown>` and `(e: unknown)` — the "fully typed surface" is
  untyped in practice.

### P2
- `ferrum.config.json` has no `$schema`, no updater endpoint/pubkey block, and
  its permission set omits most API modules.

---

## 5. CLI, dev server & bundlers (cli/*)

### P0
- **`dev.rs` spawns `npm run dev`** (`cli/src/dev.rs:30-34`,
  `Command::new(if cfg!(windows) {"npm.cmd"} else {"npm"})`) — a hard violation
  of the absolute bun-only rule. Must be `bun run dev`.
- **`dev.rs` is littered with runtime `.unwrap()` / `.expect()`** on fallible
  paths: `Client::builder().build().unwrap()` (`:48`),
  `TcpListener::bind(...).unwrap()` (`:58`), `.expect("Failed to spawn cargo
  run")` (`:68`), `axum::serve(...).unwrap()` (`:73`), and `builder.body(...)
  .unwrap()` (`:128/130/134`). Any of these panics the dev server.

### P1
- **No icon pipeline.** Linux AppImage embeds a hardcoded 1×1 placeholder PNG
  (`cli/src/main.rs:~910-916`); MSIX `AppxManifest.xml` references
  `Assets\StoreLogo.png` / `Square*Logo.png` that nothing generates
  (`bundle_windows.rs:459/476-478`) — MSIX packing will fail on a real build.
  Competitors generate the full multi-resolution icon set from one source image.
- **`dev.rs` has no true HMR** — it only injects `shim.js` and passes the WS
  through; no module reload.
- **`to_bytes(..., usize::MAX)`** in the dev proxy — unbounded request body.

### P2
- **WiX product hardcodes fixed GUIDs** — `UpgradeCode=
  "FF4F0F11-…-DA7C9B3FE111"` plus fixed component GUIDs (`bundle_windows.rs:
  628/653/659/664/673`). Every Ferrumite app built with the CLI shares the same
  MSI UpgradeCode/component GUIDs, so installing app B uninstalls/upgrades-over
  app A. GUIDs must be derived from the app identity.
- **macOS signing uses `codesign --deep` with `--timestamp=none`**
  (`bundle_macos.rs:775-777`). Apple explicitly deprecates `--deep` for
  distribution signing (sign nested code individually) and a timestamp is
  required for notarised distribution — the ad-hoc-timestamp path won't survive
  notarisation for real releases.

### Not a problem (noted for balance)
- The three bundler modules are otherwise the **most production-grade code in the
  repo**: proper `Result<_, String>` error handling, no runtime `unwrap`,
  cross-platform hard-error guards, real notarize/staple + signtool verify, and
  thorough unit tests. Keep this as the quality bar for the rest of the codebase.

---

## 6. Official plugins (plugins/ferrum-plugin-{fs,sqlite,kv})

### P1
- **`ferrum-plugin-fs` is not actually a WASM plugin** — it's plain Rust helpers;
  its own docstring (`lib.rs:12-15`) admits it "will move into a WASM module once
  the wasmtime host plumbing is finished." The flagship "sandboxed WASM plugin"
  example isn't one.
- **fs `resolve_within` rejects `..` but does not canonicalize**, so a symlink
  *inside* `base` escapes the sandbox (`lib.rs:135-143`). Tauri resolves
  symlinks. (sqlite/kv `resolve_within` share the non-canonicalizing shape but
  are lower-risk.)
- **fs `#[cfg(wasm32)] run_simple` writes its result into the input pointer** —
  aliasing/overwrite assumption that is fragile across host ABIs.

### P2
- **sqlite plugin has no parameterized-query API** — SQL is passed as a raw
  string, so any app that interpolates user input has an injection hole. `query()`
  also hardcodes `changes: 0` (`sqlite/src/lib.rs:59`). No migrations.
- **kv rewrites the entire store file on every `set`/`delete`** (O(n) writes; no
  incremental durability). `validate_key` only checks emptiness.

---

## 7. OS integration (ferrum-os) — the biggest feature-parity hole

### P1 — missing headline desktop features
- **No system tray / tray menu anywhere in `ferrum-os`.** Tray + context menu is
  a headline Tauri v2 / Electron feature. (The demo-app UI calls `tray.*` — it
  cannot work.)
- **No global shortcuts, no application menu / dock badge, no
  power/monitor/theme APIs** — all standard `globalShortcut` / app-menu /
  power-monitor equivalents are absent.
- **Clipboard supports only text + image** (`clipboard.rs:100-163`) — no
  HTML/RTF/file-list, which Tauri/Electron provide.

### P1 — production-grade violations
- **`notifications.rs:286 .expect("spawn notification worker")`** panics the
  caller if the OS refuses a thread — runtime-reachable panic.
- **`shell.rs:19-38` `open_url`/`open_path` have no scheme allow-listing** —
  `file://` or arbitrary schemes opened without policy checks; combined with
  deep-link forwarding this is an injection surface. Tauri gates by scope.

### P2
- Notifications spawn **one blocking OS thread per notification**
  (`notifications.rs`) and expose no sound/image/progress; `CloseReason::TimedOut`
  is defined but never produced.
- Dialogs silently drop custom button arrays and default/cancel indices
  (`dialogs.rs:176-199,226-248`); `save_file` injects a bogus empty-named filter
  instead of a real default extension (`:158-160`).
- Windows `show_in_folder` double-quotes the `/select` arg and treats explorer's
  nonzero exit as failure (`shell.rs:65-79`) — unreliable reveal-in-folder.

---

## 8. Networking / proxy (ferrum-net)

### P1
- **Window/App proxy scopes are unreachable from `ProxyClient::request`**
  (`client.rs:79-98`) — always passes `None` for the per-call override; the
  documented `{ proxy: ... }` path can't be hit.
- **OS system-proxy and WPAD detection are declared but unimplemented**
  (`source.rs:8-21`) — `System`/`Wpad` enum variants read nothing from WinHTTP /
  SystemConfiguration / GSettings. Tauri/Electron honor the OS proxy by default.
- **Proxy build failure silently downgrades to a direct, un-proxied client**
  (`client.rs:111-120`) — a request the user intended to route through a proxy
  egresses directly. Fail-open policy bypass; should error.

### P2
- PAC script is **recompiled (full boa JS context) on every request**
  (`client.rs:89-97`), and compile failure silently falls back to Direct.
- PAC helper set is incomplete (`pac.rs:17-130`) — missing `isInNet`,
  `myIpAddress`, `dnsResolve`, etc.; real enterprise PAC files throw → Direct.
- `pac.rs:73 .expect("just initialised")` on a request-time lazy rebuild.
- Hard-coded 30s timeouts; no redirect/DNS/TLS/cert-pinning knobs.

---

## 9. Config store & secrets (ferrum-config)

### P1
- **Config persistence is non-atomic** (`store.rs:232-244` writes the live file
  directly) — a crash mid-write corrupts the scope JSON, and the loader
  (`:91-92`) then `unwrap_or_default()`s it, **silently discarding all of the
  user's config**. Write temp+rename+fsync.

### P2
- Corrupt config files are silently reset to empty (data-loss footgun, same
  lines).
- `watch` live-reload is behind a non-default feature and leaks the watcher via
  `Box::leak`; disk-change dispatch emits a synthetic `"*"` path so listeners
  can't tell which key changed (`store.rs:259-313`).
- `SecretError::NoBackend`/`Malformed`/`AccessDenied` are never produced — a
  headless Linux "no keyring" case is indistinguishable from a transient error
  (`secret.rs:1-70`).

---

## 10. Plugin capability API (ferrum-plugin-api)

### P1
- **Unknown permission ids are `eprintln!`'d and dropped** (`capabilities.rs:
  27-41`) — the "fail closed" comment is misleading; a typo'd or malicious
  permission list is accepted with the recognized subset silently granted. Must
  return `Result` and reject.

### P2
- Capability set is a **4-bit toy** (`fs:read/fs:write/network:fetch/clipboard`)
  — no path scopes, no per-host network scoping, no shell/notification/dialog
  capabilities. Cannot express least-privilege for the OS features the framework
  itself ships. Tauri v2's ACL model is far richer.
- The cross-process capability "token" is an **unauthenticated `u64`**
  (`context.rs:8-41`) despite being documented as "cryptographic" — a compromised
  worker can forge/guess it.
- Plugin IPC/event API has no versioning, no async, and stringly-typed errors.

---

## 11. Process supervision (ferrum-process-registry)

### P1
- **Kill has a PID-reuse race and never records `Killed` status**
  (`lib.rs:214-266`) — re-signals raw PIDs after a grace sleep without verifying
  the PID still belongs to the tracked child; `ProcessStatus::Killed` is never
  produced so `list()` mislabels. Use pidfd (Linux) / job objects (Windows).
- **No restart/backoff supervision policy** (`lib.rs:99-160`) — the "supervisor"
  only reaps and reports; competitors auto-restart crashed children with backoff.

### P2
- macOS descendant discovery **shells out to `/bin/ps`** and carries ~130 lines
  of **dead sysctl code** whose buffers are discarded (`platform/macos.rs:
  28-182`) — fragile and a dead-code violation.
- Windows tree walk is a single snapshot pass that can miss descendants
  (`platform/windows.rs:35-78`).
- `kill_tree` grace wait uses `std::thread::sleep` from a tokio context, blocking
  the runtime (`lib.rs:232-266`); setting any env var forces full `env_clear`
  (`:100-119`), breaking most spawned programs.

### P3
- Dead `ProcessMetadataFile` struct ("kept for future expansion").

---

## 12. Sandbox (ferrum-sandbox) — non-functional off Linux, privileged on Linux

### P0
- **macOS: `apply_macos_sandbox_inner` always errors / re-execs the whole
  process** via deprecated `sandbox-exec` (`macos.rs:65-103`) — there is no path
  that returns `Ok` for an in-place harden. macOS sandboxing is non-functional.
- **Linux: namespaces used without `CLONE_NEWUSER`** (`linux.rs:45-77`) — EPERM
  for a normally-launched (unprivileged) desktop app; the sandbox can't apply.
- **Linux: seccomp installed without `PR_SET_NO_NEW_PRIVS`** (`linux.rs:38-42`)
  — the filter is rejected for unprivileged processes; seccomp silently fails to
  install in the common case.
- **Windows: the Job Object handle is closed immediately after assignment**
  (`windows.rs:257`) — for an unnamed single-reference job this tears down the
  memory limit and UI restrictions, making the Windows sandbox inert.

### P1
- Linux: **no filesystem confinement** and the renderer seccomp allowlist permits
  `openat/openat2/socket/sendmsg/recvmsg/ioctl` unconditionally
  (`linux.rs:83-138`) — arbitrary file open + socket creation.
- Windows: integrity-level drop uses the wrong SID RID encoding and only ever
  drops PluginWorker; renderer/GPU never lower integrity and there's no
  AppContainer (`windows.rs:140-184`). Chromium/Electron renderers run in an
  AppContainer at Low/Untrusted.
- Linux: unknown CPU arch **silently disables seccomp with an `eprintln!`**
  (`linux.rs:276-287`) — fail-open + raw-stdout violation.

---

## 13. Auto-updater (ferrum-updater) — not safe to ship

### P0
- **Signed pre-image omits security-relevant fields.** `canonical_serialization`
  (`verify.rs:105-133`) signs version/channel/sha256/url/etc. but **not
  `mandatory` or `signature_algo`** — a MITM can flip `mandatory` or downgrade
  intent without breaking the signature.
- **The downloaded artifact bytes are never signature-verified — only SHA-256'd
  against the manifest** (`staging.rs:74-140`). The manifest hash is only an
  assertion by the signer; there is no detached signature over the actual update
  file (Electron/Squirrel and Tauri both verify one).
- **Bundle format/artifact selection ignores the running platform**
  (`staging.rs:151-207`) — picks `platforms.first()` and downloads the top-level
  url/sha, so a client can apply another OS's artifact and per-platform hashes go
  unchecked.
- **The rollback handshake discards the registry and never marks the pending
  boot** (`staging.rs:327-341` — `let (_, _registry) = ...`), so crash-loop
  rollback can silently never fire.

### P1
- **`enforce_signature` config flag is dead** (`manifest.rs:133-134`,
  `lib.rs:96-97`) — verification always runs regardless; the documented dev
  bypass does nothing (and worse, implies verify is toggleable).
- **Stray `println!("raw_path_str: …")` in the extraction hot path**
  (`staging.rs:228`) — prints every archive entry path on every apply.
- **tar.gz extraction follows symlinks/hardlinks and has no size cap**
  (`staging.rs:215-237`) — a substring `".."` check does not catch symlink
  targets → path escape; no zip/tar-bomb guard.
- **Non-atomic multi-step swap can brick the install on crash**
  (`staging.rs:151-207`) — three separate rename/extract steps with no recovery
  marker between them.
- **Auto-rollback only triggers on differing build id** (`rollback.rs:100-112`)
  — a crashing new build with the same version string is treated as a same-build
  restart and never rolled back.

### P2
- Rollback state writes are best-effort and non-atomic (`rollback.rs:183-194`).
- Home-grown semver mishandles pre-release ordering and malformed input
  (`lib.rs:139-170`).
- No delta/differential or resumable downloads (`staging.rs:84` truncates
  partials).

---

## 14. Single-instance & deep links (ferrum-single-instance)

### P1
- **`lib.rs:304 .expect("spawn single-instance server thread")`** — startup
  panic on thread-spawn failure.
- **No mechanism to raise/focus the existing window** (`lib.rs:174-363`) — the
  primary receives the secondary's argv/deep-link on a channel but nothing brings
  its window forward. That focus behavior is the whole point of single-instance,
  and the doc comment (`:16-24`) promises it.

### P2
- Rebind race can drop a deep link (`lib.rs:244-302`): a secondary arriving in
  the tombstone window gets `NoPrimary` and exits without delivering its payload;
  meta writes are torn-write-prone.
- macOS lock path contradicts documented layout and isn't per-bundle
  (`unix_impl.rs` vs `lib.rs:29-37`); no stale-lock takeover.
- Windows scheme registration shells out to `reg.exe` per key (`bundle.rs:
  120-181`) instead of the registry API — slow, quoting-fragile, silently fails
  under restricted environments.

---

## 15. Reference app (demo-app) — advertised as real, actually a mockup

### P1
- **The demo-app UI drives APIs that do not exist**: `window.ferrum.tray.*`,
  `window.ferrum.os.clipboard.clearText`, `window.ferrum.shm.*`,
  `window.ferrum.process.onStdoutChunk/spawn` (`demo-app/ui/index.html:
  335-460`). None are implemented in the shim/host (see §2/§3/§4/§7), and even
  the implemented `invoke()` calls hang because the shim never resolves. Every
  button in the reference app fails. `boot.md §4/§7` require demo-app to be a
  real, building, working app — it is a non-functional showcase.

### P2
- `demo-app/src/main.rs` only registers two trivial `greet` commands and uses the
  minimal `WindowBuilder` surface — it cannot exercise the framework's breadth
  because that breadth (§3) isn't implemented.

---

## 16. Suggested fix order (to reach "beats Electron/Tauri" fastest)

1. **Make one IPC call work end-to-end.** Fix `shim.js` promise resolution (§3/§4
   P0), bind the missing `builtin_channels` handlers, and make the bridge-contract
   analyser read the *real* handler set. Nothing else matters until a round-trip
   `invoke` returns a value.
2. **Fix input** (§1 keyboard P0) and **the per-resource UI-thread stall** (§1
   protocol P0) — without these the renderer, however capable, is unusable.
3. **Make the capability system real** (§2 P0 block) and **turn WASM isolation on**
   (§2 P0) — this is the security identity of the product.
4. **Close the memory-safety holes** in codec/shm (§2 P0) — these are UB /
   data-race today.
5. **Make the updater safe** (§13 P0) — sign the full manifest + the artifact
   bytes, select by platform, and persist the rollback handshake.
6. **Ship the missing OS features** — tray, global shortcuts, app menu, richer
   clipboard (§7) — the visible parity gap with Tauri/Electron.
7. **Make sandboxing actually apply** on all three OSes (§12).
8. **Migrate `dev.rs` off `npm` to `bun`** and kill the runtime `unwrap`s (§5 P0),
   then add the icon pipeline (§5 P1).
9. **Atomic writes everywhere** (config §9, rollback §13) to stop silent data loss.
10. **Make the demo-app genuinely exercise the real API** (§15) so it doubles as
    an end-to-end test and a living spec.

> Note on method: five of the six code clusters were read via subagents and one
> (CLI/bundlers/plugins/demo-app) was read inline in the main session after its
> subagent repeatedly failed on transient API errors. All line citations are from
> the current `four-process` branch. No code was modified to produce this audit.
