// packages/test/test_shim_isolation.js — P-05 context-isolation smoke
//
// Loads `packages/api/shim.js` into a fresh V8 context, then asserts
// the sealing guarantees the shim now ships:
//
//   1. `window.ferrum` is non-writable (page can't `window.ferrum = {...}`)
//   2. `window.ferrum` is non-configurable (page can't `delete window.ferrum`)
//   3. The bridge object itself is frozen (page can't replace
//      `window.ferrum.invoke` with `window.ferrum.invoke = evilFn`)
//
// These are NOT a replacement for a true isolated world
// (Electron's `contextBridge`). They are the strongest guarantees
// the shim can provide while still running in the same JS world as
// page scripts. P-05 long-term: track Servo's isolated-world
// progress.

'use strict';

const fs = require('fs');
const path = require('path');
const vm = require('vm');

const SCRIPT_DIR = __dirname;
const WORKSPACE_ROOT = path.resolve(SCRIPT_DIR, '..', '..');
const SHIM_PATH = path.join(WORKSPACE_ROOT, 'packages', 'api', 'shim.js');

function loadShim() {
    const window = {
        __ferrum_callbacks: {},
        __ferrum_listeners: {},
        __ferrum_binary_listeners: {},
        __ferrum_window_listeners: {},
        __ferrum_process_listeners: {},
        __ferrum_proxy_listeners: {},
        __ferrum_notification_listeners: {},
        __ferrum_process_stream_listeners: { stdout: [], stderr: [] },
        addEventListener: () => {},
        fetch: () => Promise.resolve({ ok: true, status: 200 }),
    };
    const context = {
        window,
        fetch: () => Promise.resolve({ ok: true, status: 200 }),
    };
    vm.createContext(context);
    const code = fs.readFileSync(SHIM_PATH, 'utf8');
    vm.runInContext(code, context, { filename: 'shim.js' });
    return { window: context.window };
}

let failures = 0;
function assert(cond, msg) {
    if (cond) {
        console.log(`  ok   ${msg}`);
    } else {
        console.error(`  FAIL ${msg}`);
        failures += 1;
    }
}

const { window } = loadShim();

// 1. window.ferrum exists and has the expected shape.
assert(window.ferrum, 'window.ferrum is defined');
assert(typeof window.ferrum.invoke === 'function', 'window.ferrum.invoke is a function');

// 2. The property descriptor for `ferrum` must be non-writable
//    and non-configurable. This is what stops `window.ferrum = {...}`
//    from silently swapping the bridge.
const desc = Object.getOwnPropertyDescriptor(window, 'ferrum');
assert(desc, 'window has its own `ferrum` property descriptor');
assert(desc.writable === false, '`ferrum` descriptor is non-writable');
assert(desc.configurable === false, '`ferrum` descriptor is non-configurable');

// 3. The bridge object itself must be frozen — no method replacement.
assert(Object.isFrozen(window.ferrum), 'window.ferrum is frozen');

// 4. Direct attempts to tamper must throw / silently fail in
//    strict mode (V8 enforces strict rules on frozen objects).
let threwOnAssign = false;
try {
    // `use strict` not declared here — V8 still throws on
    // assignment to a frozen object's property.
    window.ferrum.invoke = function evil() { return 'pwned'; };
} catch (_) {
    threwOnAssign = true;
}
assert(threwOnAssign, 'assignment to frozen bridge property throws');
assert(typeof window.ferrum.invoke === 'function', 'invoke is still a function after tamper attempt');

// 5. Direct `window.ferrum = {...}` in non-strict mode silently
//    fails because the descriptor is non-writable. V8 reports a
//    failure but does not throw — that's the contract.
let sawReplaceAttempt = false;
try {
    // Strict mode is required for V8 to *throw* on a non-writable
    // assignment. Without it, the assignment is dropped silently.
    // Either outcome is acceptable; what matters is that the bridge
    // reference does not change.
    const before = window.ferrum;
    window.ferrum = { invoke: function() { return 'pwned'; } };
    sawReplaceAttempt = window.ferrum === before;
} catch (_) {
    sawReplaceAttempt = true;
}
assert(sawReplaceAttempt, 'window.ferrum = {...} does not replace the bridge');

// 6. `delete window.ferrum` must fail (configurable: false).
let deleteThrew = false;
try {
    delete window.ferrum;
} catch (_) {
    deleteThrew = true;
}
assert(
    deleteThrew || window.ferrum !== undefined,
    'delete window.ferrum cannot remove the bridge'
);

if (failures > 0) {
    console.error(`\nFAIL: ${failures} shim isolation assertion(s) failed`);
    process.exit(1);
}
console.log('\nPASS: shim.js honours the P-05 context-isolation contract');