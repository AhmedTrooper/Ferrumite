# Security model (P-05 / P-25 / P-26)

Ferrumite's security stance is **layered defence** — no single
mechanism is asked to do all the work. This page documents what each
layer actually enforces, what it doesn't, and how the layers compose
into a defensible threat model.

## Honest comparison vs Electron / Tauri

| | Electron (production) | Tauri v2 | Ferrumite |
|---|---|---|---|
| JS ⇄ Rust bridge world | Isolated world (`contextBridge`) | Isolated world (`@tauri-apps/api`) | **Same world** — see P-05 below |
| Default render-process sandbox | `sandbox: true` | OS webview sandbox (WebView2 / WKWebView / WebKitGTK) | App helper applies OS profile; `core.kernel_isolation_active()` is the truth |
| IPC surface | `ipcRenderer.invoke` + capability list | `invoke` + capability list | `window.ferrum.invoke` + `permissions.rules` allowlist |
| Default CSP | User's responsibility | Tauri ships `default-src 'self'` by default | `ferrum.config.template.json` ships self-only CSP |
| Navigation allowlist | App's responsibility | Capability-based | `allow_navigation` glob list, enforced on every `NavigationRequest` (P-25) |

**The single biggest gap today** is the bridge world — Electron and
Tauri both run page scripts in a JS world that cannot reach the
privileged IPC object. Servo doesn't yet expose an isolated-world
API, so the bridge (`window.ferrum`) and the page scripts share the
same world. P-05 documents the mitigations we ship today and the
long-term path.

## P-05: bridge hardening (current)

Three guarantees the shim provides even from the page world:

1. **`window.ferrum` is non-writable** — page code cannot run
   `window.ferrum = {...}` and silently swap the bridge. V8 enforces
   this via the property descriptor; in strict mode the assignment
   throws, in sloppy mode it's silently dropped.
2. **`window.ferrum` is non-configurable** — `delete window.ferrum`
   fails, so a malicious script can't remove the binding and
   replace it from scratch.
3. **The bridge object is frozen** — even if a page reaches
   `window.ferrum.invoke`, it cannot replace the function with
   `window.ferrum.invoke = evilFn`. V8 throws on assignment to a
   frozen property.

The contract is enforced and tested by
`packages/test/test_shim_isolation.js`. Ten assertions, runnable
locally with `bun run packages/test/test_shim_isolation.js`.

Applications can make their requirement machine-enforceable with
`security.bridge_isolation`. The current Servo 0.3 backend accepts
`"best_effort"` and refuses startup for `"required"`. This prevents a
production deployment from silently treating object freezing as a separate
JavaScript realm.

### What this DOES NOT defend

- **Page code that genuinely has the bridge can still call it.** If
  a page is trusted enough to load, it's trusted enough to call any
  handler the user granted. The capability enforcer
  (`CentralizedCapabilityEnforcer`) is the real permission boundary —
  a compromised page can't bypass it just by reaching
  `window.ferrum.invoke('process:spawn', ...)`.
- **The shim itself can be replaced by reinstalling itself.** The
  shim is plain JS in the same world; anything that can rewrite the
  UserScript injection point (which is in the helper process, not
  the page) can defeat any shim-from-the-same-world scheme. This is
  why Electron's `contextBridge` uses a true isolated world.
- **DOM-level event hijacking.** A page can still
  `window.addEventListener('ferrum-event', ...)` to intercept
  framework-pushed events; this is the intended shape (the shim's
  `listen` API wraps the same primitive) but it means a malicious
  page sees every framework event the helper fans out. If your app
  surfaces secrets via events, don't load untrusted pages.

### Long-term: track Servo's isolated-world progress

Adding a true isolated world requires an engine-level API and implementation:
an isolated global per WebView plus a validated, structured-clone boundary to
the page world. Servo 0.3 exposes neither through its embedder API. When that
capability lands, Ferrumite can advertise it through the existing engine
capability check and allow `bridge_isolation: "required"` to boot.

## Short-term mitigation: forbid remote content by default

The defensible position until Servo's isolated world lands is to
**never load untrusted remote pages**. P-02 ships this as the
framework default:

- `allow_navigation: []` in `ferrum.config.template.json` and in the
  `examples/*/ferrum.config.json` scaffolds.
- The App helper's `request_navigation` (P-25) blocks any URL whose
  scheme/host doesn't match:
  - `about:*` (blank pages)
  - `ferrum://` (asset protocol)
  - `http://127.0.0.1:*` (embedded asset server)
  - `https://*.ferrum.app` (declared custom app domains)
  - Any pattern in the user's `allow_navigation` glob list

The blocked page receives a `ferrum-navigation-blocked` CustomEvent
so app code can offer "open in system browser" via
`window.ferrum.shell.openUrl`.

The typed package exposes the same payload through `onNavigationBlocked`:

```ts
import { onNavigationBlocked } from '@ferrumite/api/security';
import { openUrl } from '@ferrumite/api/shell';

const unsubscribe = onNavigationBlocked(async ({ url }) => {
  if (url.startsWith('https://docs.example.com/')) {
    await openUrl(url);
  }
});
```

Opening a blocked URL externally is a separate privileged action and requires
the `shell:open-url` capability. Validate the destination in application code;
do not automatically open every blocked navigation.

**Operational rule:** any app that adds an entry to
`allow_navigation` should treat that origin's content as untrusted.
Don't put user input there. Don't put authentication flows there.
The whole point of an empty default is to force that decision
explicitly.

## Layer composition (the threat model)

The framework's stance is: assume any loaded page is hostile, then
prove it can't reach anything you didn't grant it.

| Layer | What it does | Where it lives |
|---|---|---|
| 1. Capability enforcer | Rejects invoke commands whose `permission_id` isn't in `permissions.rules` (plus optional per-window/origin `bindings`). Default-deny. | `crates/ferrum-core/src/host/enforcer.rs` |
| 2. Navigation allowlist (P-25) | Blocks navigations to off-list origins and dangerous schemes (`javascript:`, `data:`, `vbscript:`, `file:`). Fires `ferrum-navigation-blocked` event. | `crates/ferrum-core/src/app_process.rs` (`request_navigation`) + `security_policy.rs` |
| 3. CSP header middleware | Injects `Content-Security-Policy` HTTP headers in localhost HTTP asset-server mode (`asset_protocol: "http"` / dev proxy). Note: `app_process.rs::load_web_resource` does not inject CSP headers, and `ferrum_protocol.rs` (`ferrum://`) does not attach a `Content-Security-Policy` header yet. | `crates/ferrum-api/src/asset_server.rs` |
| 4. Kernel sandbox (P-03) | OS-level isolation of each helper process (`strict` by default; aborts on failure). Linux namespaces+seccomp requires `CAP_SYS_ADMIN` today; Windows uses JobObject+MIC (not AppContainer, memory limit flag unset); macOS SBPL backend is currently incomplete/broken. See `docs/sandbox_privileges.md`. | `crates/ferrum-sandbox/src/{linux,macos,windows}.rs` |
| 5. Plugin mesh (P-21) | Each plugin runs in its own fuel-bounded `wasmtime` worker process with a per-instance capability token and per-plugin manifest; deny-by-default. | `crates/ferrum-core/src/plugin_host/mod.rs` + `plugin_worker/` |
| 6. Shim isolation (P-05) | Freezes the JS bridge object so page scripts can't replace it. Best-effort until Servo ships an isolated world. | `packages/api/shim.js` |
| 7. Process registry | Tracked child processes (binaries, shell commands, App helper) flow through one tree that can be enumerated and force-terminated. | `crates/ferrum-process-registry/src/` |
| 8. Sandbox attestation (P-03) | The App helper (`--type=app`) reports its kernel sandbox outcome to Main; `core.kernel_isolation_active()` is the source of truth for "kernel isolation" claims (`plugin-broker` and `plugin-worker` do not report attestation yet). | `crates/ferrum-core/src/lib.rs` |

## App-helper crash supervision

The Main process supervises the App helper with the `app.helper_restart`
configuration block. Non-zero exits are retried with bounded, saturating
exponential backoff. Before a replacement helper is registered, the dead IPC
node is removed so commands cannot target a stale channel.

When restart is disabled or `max_attempts` is exhausted, `App::run()` returns
`FerrumError::AppHelperCrashed` with the attempt count and exit code. Ferrumite
does not call `process::exit`, so application destructors and embedding-process
error handling still run.

Main and the App helper also share a framework-internal `WatchdogPing` /
`WatchdogPong` contract. Each probe carries a nonce that the helper must echo,
preventing a delayed response from satisfying a newer liveness check. These
messages remain inside the process mesh and are never exposed as unsolicited
page events.

The interval and timeout are configured under `app.helper_restart`; timeout
enforcement terminates only the currently registered helper generation and
then re-enters the bounded restart policy.

A page that bypasses one layer still has to defeat the next. The
kernel sandbox + plugin mesh + capability enforcer + CSP
combination is what the framework defends; the shim's freeze is
defence in depth, not the load-bearing wall.
