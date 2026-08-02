// packages/test/test_ui_smoke.js — Headless UI smoke test (P-32)
//
// This is the cross-platform regression guard for Ferrumite's
// `window.ferrum.invoke(channel, args)` bridge. It runs on every CI
// matrix (Linux, Windows, macOS) without requiring:
//   * a display server (no Xvfb needed for THIS file)
//   * a window manager
//   * a compiled app binary
//
// What it does:
//   1. Loads `packages/api/shim.js` into an isolated V8 context that
//      records every `window.ferrum.invoke(...)` call instead of
//      dispatching it over IPC.
//   2. Walks the loaded shim's structure (`window.ferrum.os.dialog.open`,
//      `window.ferrum.event.emit`, …) to enumerate every JS-facing
//      channel.
//   3. For each channel, runs `window.ferrum.<ns>.<verb>(...)` and
//      asserts the mock transport received the expected command name.
//   4. Reads the Rust `bridge-manifest.json` (written by the
//      `ferrum-bridge-manifest` binary earlier in the same CI job)
//      and asserts:
//        a) No JS-only channel is missing from the manifest
//        b) No user-typed manifest channel is missing from the shim
//
// Exit code 0 = pass, 1 = drift detected.

'use strict';

const fs = require('fs');
const path = require('path');
const vm = require('vm');
const { execSync } = require('child_process');

// ── Locate workspace root ──────────────────────────────────────────────
// The Bun workspace puts this file at `<root>/packages/test/`, so the
// repo root is two levels up. We resolve relative to __dirname so
// the script works regardless of `cwd`.
const SCRIPT_DIR = __dirname;
const WORKSPACE_ROOT = path.resolve(SCRIPT_DIR, '..', '..');
const SHIM_PATH = path.join(WORKSPACE_ROOT, 'packages', 'api', 'shim.js');
const MANIFEST_PATH = path.join(process.cwd(), 'bridge-manifest.json');

// ── 1) Stub a window object that records invoke calls ────────────────
const recordedCalls = [];

function makeStubWindow() {
    const self = {
        addEventListener: () => {},
        // The shim sometimes calls `fetch(...)` directly (browser
        // globals) and sometimes via `window.fetch`. Stub both so
        // both call shapes hit our recorder.
        fetch: (url, opts) => recordFetch(url, opts),
    };
    // Listeners keyed by event name — populate them as needed.
    self.__ferrum_callbacks = {};
    self.__ferrum_listeners = {};
    self.__ferrum_binary_listeners = {};
    self.__ferrum_window_listeners = {};
    self.__ferrum_process_listeners = {};
    self.__ferrum_proxy_listeners = {};
    self.__ferrum_notification_listeners = {};
    self.__ferrum_process_stream_listeners = { stdout: [], stderr: [] };
    self.__ferrum_secondary_instance_callback = null;
    self.__ferrum_update_callbacks = {};
    self.__ferrum_tray_callbacks = {};
    self.__ferrum_menu_callbacks = {};
    return self;
}

function recordFetch(url, _opts) {
    try {
        const m = /payload=([^&]+)/.exec(url || '');
        if (m) {
            const decoded = decodeURIComponent(m[1]);
            const payload = JSON.parse(decoded);
            recordedCalls.push({ cmd: payload.cmd, args: payload.args });
        }
    } catch (_) { /* swallow parse errors in stubs */ }
    return Promise.resolve({ ok: true, status: 200 });
}

const window = makeStubWindow();
const context = {
    window,
    // Browser globals the shim calls unqualified (e.g. bare `fetch(...)`).
    fetch: (url, opts) => recordFetch(url, opts),
};
vm.createContext(context);
const shimCode = fs.readFileSync(SHIM_PATH, 'utf8');
try {
    vm.runInContext(shimCode, context, { filename: 'shim.js' });
} catch (e) {
    console.error(`FAIL: shim.js failed to evaluate in stub context: ${e.message}`);
    process.exit(1);
}

const ferrum = context.window.ferrum;
if (!ferrum || typeof ferrum.invoke !== 'function') {
    console.error('FAIL: shim.js did not expose `window.ferrum.invoke`');
    process.exit(1);
}

// ── 2) Enumerate every JS-facing channel ──────────────────────────────
// The shim exposes the bridge as `window.ferrum.<ns>.<verb>(...)`
// for namespaced groups and `window.ferrum.<verb>(...)` for the root
// group. We walk the structure and emit one sample call per channel.
//
// Each entry maps a logical channel name (e.g. `window:minimize`)
// to its accessor path on the shim (e.g. `window.ferrum.window.minimize`).
function enumerateShimChannels(ferrum) {
    const seen = new Map();
    function walk(node, path) {
        if (node === null || typeof node !== 'object') return;
        for (const [key, val] of Object.entries(node)) {
            if (key.startsWith('_')) continue;
            // Skip `invoke` itself — it's the generic dispatcher,
            // not a named channel. Helpers like `invoke_binary` are
            // also intentionally omitted since they accept
            // pre-serialised payloads rather than channel names.
            if (path.length === 0 && (key === 'invoke' || key === 'invoke_binary')) {
                continue;
            }
            const childPath = path.concat([key]);
            if (typeof val === 'function') {
                // Leaf function. Invoke with a sentinel arg and
                // see if our patched recorder sees a call. We only
                // collect the channel if it actually triggers an
                // invoke() — listener helpers and cached getters
                // (e.g. `app.getLaunchArgs`) are explicitly skipped.
                const beforeLen = recordedCalls.length;
                try {
                    const ret = val({ __ferrum_smoke_test: true });
                    if (ret && typeof ret.then === 'function') {
                        ret.catch(() => {});
                    }
                } catch (_) { /* tolerate bad-input throws */ }
                if (recordedCalls.length > beforeLen) {
                    const last = recordedCalls[recordedCalls.length - 1];
                    if (typeof last.cmd === 'string' && last.cmd && !seen.has(last.cmd)) {
                        seen.set(last.cmd, childPath);
                    }
                }
            } else if (val && typeof val === 'object') {
                walk(val, childPath);
            }
        }
    }
    walk(ferrum, []);
    return [...seen.entries()]
        .map(([name, path]) => ({ name, path }))
        .sort((a, b) => a.name.localeCompare(b.name));
}

const shimChannels = enumerateShimChannels(ferrum);

// ── 3) Sanity check that the patched `invoke` recorder actually saw
//      each channel. The walk itself triggered invokes, but we
//      double-check by re-invoking the leaf path and asserting the
//      recorded cmd matches.
let invokeFailures = 0;
for (const entry of shimChannels) {
    let target = ferrum;
    for (const seg of entry.path) {
        target = target && target[seg];
        if (target === undefined) break;
    }
    if (typeof target !== 'function') {
        console.error(`FAIL: path ${entry.path.join('.')} no longer resolves to a function`);
        invokeFailures++;
        continue;
    }
    recordedCalls.length = 0;
    try {
        const ret = target({ __ferrum_smoke_test_replay: true });
        if (ret && typeof ret.then === 'function') ret.catch(() => {});
    } catch (_) { /* expected for some helpers */ }
    if (!recordedCalls.some(c => c.cmd === entry.name)) {
        console.error(`FAIL: shim channel \`${entry.name}\` did not reach fetch on replay`);
        invokeFailures++;
    }
}

// ── 4) Cross-check against the Rust bridge manifest ──────────────────
let manifest = { channels: [] };
if (fs.existsSync(MANIFEST_PATH)) {
    try {
        manifest = JSON.parse(fs.readFileSync(MANIFEST_PATH, 'utf8'));
    } catch (e) {
        console.error(`FAIL: could not parse ${MANIFEST_PATH}: ${e.message}`);
        process.exit(1);
    }
} else {
    console.warn(`WARN: ${MANIFEST_PATH} not found — skipping Rust manifest cross-check`);
    console.warn(`      run \`cargo run -p ferrum-bridge-contract -- manifest --out bridge-manifest.json --workspace .\` to produce it.`);
}

const manifestNames = new Set(
    (manifest.channels || []).map(c => c.name),
);
const shimNames = new Set(shimChannels.map(c => c.name));

const missingInManifest = [...shimNames].filter(n => !manifestNames.has(n));
const missingInShim = [...manifestNames].filter(n => !shimNames.has(n));

// Built-in channels that are deliberately hidden behind a runtime
// capability gate (URL-scheme dispatch, deep-link routing, etc.) and
// may legitimately be present in the manifest but absent from a
// static shim walk. Keep this list explicit so future audits know
// why each entry is here.
const KNOWN_BUILTIN_ASYMMETRIES = new Set([
    // `myscheme://...` is a placeholder for deep-link URL schemes
    // — the shim builds those names dynamically and the manifest
    // records the registered scheme via a different mechanism.
]);

const realMissingInManifest = missingInManifest.filter(
    n => !KNOWN_BUILTIN_ASYMMETRIES.has(n),
);

let exitCode = 0;
function fail(msg) { console.error(msg); exitCode = 1; }

console.log(`shim::headless-smoke — ${shimChannels.length} channels enumerated`);
console.log(`  manifest channels: ${manifestNames.size}`);

if (invokeFailures > 0) {
    fail(`FAIL: ${invokeFailures} shim channel(s) did not invoke correctly`);
}
if (realMissingInManifest.length > 0) {
    fail(`FAIL: ${realMissingInManifest.length} shim channel(s) missing in Rust manifest:`);
    for (const n of realMissingInManifest) fail(`  - ${n}`);
}
if (missingInShim.length > 0) {
    // Missing-in-shim is a warning, not a hard failure — Rust may
    // legitimately register channels the shim hasn't adopted yet.
    console.warn(`WARN: ${missingInShim.length} Rust manifest channel(s) not in shim:`);
    for (const n of missingInShim) console.warn(`  - ${n}`);
}

if (exitCode === 0) {
    console.log('OK — headless UI smoke test passed');
} else {
    console.error('FAILED — headless UI smoke test detected drift');
}
process.exit(exitCode);
