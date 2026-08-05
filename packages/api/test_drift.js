const fs = require('fs');
const path = require('path');
const vm = require('vm');

const shimCode = fs.readFileSync(path.join(__dirname, 'shim.js'), 'utf8');

// Set up a mock browser environment to safely evaluate the shim.js code in an isolated V8 context
const browserEventHandlers = {};
const transportRequests = [];
const context = {
    encodeURIComponent,
    setTimeout,
    clearTimeout,
    document: {
        createElement: () => ({ setAttribute: () => {}, textContent: '' }),
        head: { appendChild: () => {} },
        documentElement: { appendChild: () => {} }
    },
    window: {
        fetch: (url, options) => {
            transportRequests.push({ url, options });
            return Promise.resolve({ ok: true });
        },
        addEventListener: (name, handler) => { browserEventHandlers[name] = handler; },
        __ferrum_callbacks: {},
        __ferrum_listeners: {},
        __ferrum_binary_listeners: {},
        __ferrum_window_listeners: {},
        __ferrum_process_listeners: {},
        __ferrum_proxy_listeners: {},
        __ferrum_notification_listeners: {},
        __ferrum_process_stream_listeners: {}
    }
};
vm.createContext(context);
try {
    vm.runInContext(shimCode, context);
} catch (e) {
    console.error("Failed to evaluate shim.js:", e);
    process.exit(1);
}

const shimFerrum = context.window.ferrum;

let helperEvents = 0;
shimFerrum.process.onHelperStarted(() => { helperEvents += 1; });
const processEventHandler = browserEventHandlers['ferrum-process-event'];
processEventHandler({ detail: { kind: 'helper-started', id: 'app-helper:42', pid: 42, data: { role: 'app-helper' } } });
processEventHandler({ detail: { kind: 'helper-started', id: 'app-helper:42', pid: 42, data: { role: 'forged' } } });
processEventHandler({ detail: { kind: 'unknown-kind', id: 'app-helper:42', pid: 42, data: { role: 'app-helper' } } });
if (helperEvents !== 1) {
    console.error(`Process event validation failed: expected 1 accepted helper event, got ${helperEvents}`);
    process.exit(1);
}

let recoveryEvents = 0;
shimFerrum.process.onHelperRecovered((event) => {
    recoveryEvents += 1;
    if (event.data.attempt !== 1 || event.data.previous_pid !== 42 ||
        event.data.new_pid !== 43 || event.data.restored_windows.join(',') !== 'main,settings') {
        throw new Error('Helper recovery payload changed');
    }
});
processEventHandler({ detail: { kind: 'helper-recovered', id: 'app-helper:43', pid: 43, data: {
    role: 'app-helper', attempt: 1, previous_pid: 42, new_pid: 43,
    restored_windows: ['main', 'settings'], configured_windows: ['main'], runtime_windows: ['settings']
} } });
processEventHandler({ detail: { kind: 'helper-recovered', id: 'app-helper:43', pid: 43, data: {
    role: 'app-helper', attempt: 0, previous_pid: 42, new_pid: 43, restored_windows: ['main'], configured_windows: ['main'], runtime_windows: []
} } });
processEventHandler({ detail: { kind: 'helper-recovered', id: 'app-helper:43', pid: 43, data: {
    role: 'app-helper', attempt: 1, previous_pid: 42, new_pid: 99, restored_windows: ['main'], configured_windows: ['main'], runtime_windows: []
} } });
if (recoveryEvents !== 1) {
    console.error(`Process recovery validation failed: expected 1 accepted event, got ${recoveryEvents}`);
    process.exit(1);
}
let exhaustedEvents = 0;
shimFerrum.process.onHelperRecoveryExhausted(() => { exhaustedEvents += 1; });
processEventHandler({ detail: { kind: 'helper-recovery-exhausted', id: 'app-helper:43', pid: 43,
    data: { role: 'app-helper', attempts: 3, max_attempts: 3 } } });
processEventHandler({ detail: { kind: 'helper-recovery-exhausted', id: 'app-helper:43', pid: 43,
    data: { role: 'app-helper', attempts: 4, max_attempts: 3 } } });
if (exhaustedEvents !== 1) {
    console.error(`Recovery exhaustion validation failed: expected 1 accepted event, got ${exhaustedEvents}`);
    process.exit(1);
}

async function verifyInvokeTransport() {
    const invokePromise = shimFerrum.invoke('test:transport', { value: 'ok' });
    await Promise.resolve();
    if (transportRequests.length !== 1) {
        throw new Error(`Invoke transport emitted ${transportRequests.length} requests instead of 1`);
    }
    const request = transportRequests[0];
    if (request.options?.method !== 'POST') {
        throw new Error(`Invoke transport used ${request.options?.method || 'no'} method instead of POST`);
    }
    const parsed = new URL(request.url);
    const envelope = JSON.parse(parsed.searchParams.get('payload'));
    if (parsed.hostname !== 'ferrum.invoke' || envelope.cmd !== 'test:transport') {
        throw new Error('Invoke transport URL or envelope drifted');
    }
    context.window.__ferrum_callbacks[envelope.id].resolve({ ok: true });
    await invokePromise;

    const oversized = 'x'.repeat(64 * 1024 + 1);
    let rejected = false;
    try {
        await shimFerrum.invoke('test:oversized', { oversized });
    } catch (error) {
        rejected = String(error).includes('exceeds 64 KiB');
    }
    if (!rejected || transportRequests.length !== 1) {
        throw new Error('Oversized invoke payload was not rejected before transport');
    }
}

// The typed façade (src/os.ts) declares the developer contract: camelCase
// option names that the shim translates to the snake_case wire format
// consumed by crates/ferrum-core/src/commands/os.rs. This probe drives
// every dialog method through the real invoke transport and asserts the
// translation, so a rename on either side fails CI instead of silently
// dropping caller-supplied values.
async function verifyDialogOptionMapping() {
    const takeWireArgs = async (invocation, expectedCmd) => {
        await Promise.resolve();
        if (transportRequests.length !== 1) {
            throw new Error(`Dialog invoke emitted ${transportRequests.length} requests instead of 1`);
        }
        const request = transportRequests.shift();
        const envelope = JSON.parse(new URL(request.url).searchParams.get('payload'));
        if (envelope.cmd !== expectedCmd) {
            throw new Error(`Dialog invoke used ${envelope.cmd} instead of ${expectedCmd}`);
        }
        context.window.__ferrum_callbacks[envelope.id].resolve({ ok: null });
        await invocation;
        return envelope.args;
    };

    const openArgs = await takeWireArgs(
        shimFerrum.os.dialog.openFile({
            title: 'Open',
            initialDirectory: '/tmp/docs',
            initialFileName: 'main.rs',
            filters: [{ name: 'Rust', extensions: ['rs'] }]
        }),
        'os:dialog:open-file'
    );
    if (openArgs.multiple !== false || openArgs.folder !== false ||
        openArgs.title !== 'Open' ||
        openArgs.initial_dir !== '/tmp/docs' || openArgs.initial_file !== 'main.rs' ||
        JSON.stringify(openArgs.filters) !== JSON.stringify([{ name: 'Rust', extensions: ['rs'] }])) {
        throw new Error('openFile option mapping drifted from the typed contract');
    }

    const openManyArgs = await takeWireArgs(
        shimFerrum.os.dialog.openFiles({ initialDirectory: '/tmp/docs' }),
        'os:dialog:open-file'
    );
    if (openManyArgs.multiple !== true || openManyArgs.initial_dir !== '/tmp/docs') {
        throw new Error('openFiles option mapping drifted from the typed contract');
    }

    const folderArgs = await takeWireArgs(
        shimFerrum.os.dialog.openFolder({ title: 'Pick', initialDirectory: '/tmp/docs' }),
        'os:dialog:open-folder'
    );
    if (folderArgs.folder !== true || folderArgs.title !== 'Pick' ||
        folderArgs.initial_dir !== '/tmp/docs' || folderArgs.initial_file !== null) {
        throw new Error('openFolder option mapping drifted from the typed contract');
    }

    const saveArgs = await takeWireArgs(
        shimFerrum.os.dialog.saveFile({
            initialDirectory: '/tmp/docs',
            initialFileName: 'out.txt',
            defaultExtension: 'txt'
        }),
        'os:dialog:save-file'
    );
    if (saveArgs.initial_dir !== '/tmp/docs' || saveArgs.initial_file !== 'out.txt' ||
        saveArgs.default_extension !== 'txt') {
        throw new Error('saveFile option mapping drifted from the typed contract');
    }

    const messageArgs = await takeWireArgs(
        shimFerrum.os.dialog.message({
            message: 'Continue?',
            title: 'Confirm',
            level: 'warning',
            buttons: ['Yes', 'No'],
            defaultButton: 0,
            cancelButton: 1
        }),
        'os:dialog:message'
    );
    if (messageArgs.message !== 'Continue?' || messageArgs.title !== 'Confirm' ||
        messageArgs.level !== 'warning' ||
        JSON.stringify(messageArgs.buttons) !== JSON.stringify(['Yes', 'No']) ||
        messageArgs.default_button !== 0 || messageArgs.cancel_button !== 1) {
        throw new Error('message option mapping drifted from the typed contract');
    }
}

// Parse the loaded shim structure to build a map of all available modules and their functions
const manifest = {};
for (const [mod, methods] of Object.entries(shimFerrum)) {
    if (typeof methods === 'object' && methods !== null) {
        manifest[mod] = [];
        for (const [func, val] of Object.entries(methods)) {
            if (typeof val === 'function' && !func.startsWith('_')) {
                manifest[mod].push(func);
            } else if (typeof val === 'object' && val !== null && !func.startsWith('_')) {
                // Traverse nested object properties to capture grouped sub-functions like os.notification.*
                for (const [subFunc, subVal] of Object.entries(val)) {
                    if (typeof subVal === 'function' && !subFunc.startsWith('_')) {
                        manifest[mod].push(func + '.' + subFunc);
                    }
                }
            }
        }
        manifest[mod].sort();
    }
}
const rootMethods = [];
for (const [func, val] of Object.entries(shimFerrum)) {
    if (typeof val === 'function' && !func.startsWith('_')) {
        rootMethods.push(func);
    }
}
rootMethods.sort();
manifest['core'] = rootMethods;

console.log("Shim Manifest:", JSON.stringify(manifest, null, 2));
fs.writeFileSync(path.join(__dirname, 'manifest.json'), JSON.stringify(manifest, null, 2));

// Load the built TypeScript API library to compare its exported shape against the shim manifest
const api = require('./dist/index.js');
let hasError = false;

const packageOnlyMethods = {
    app: new Set(['getName', 'getVersion', 'getIdentifier'])
};

const expectedInvokeErrorCodes = [
    'IPC_ORIGIN_DENIED',
    'WINDOW_IDENTITY_MISMATCH',
    'INVOKE_QUEUE_FULL',
    'INVOKE_SERIALIZATION_FAILED',
    'MAIN_PROCESS_UNAVAILABLE'
];
if (JSON.stringify(Object.values(api.FerrumInvokeErrorCode).sort()) !==
    JSON.stringify(expectedInvokeErrorCodes.sort())) {
    console.error('Typed invoke error-code contract drifted');
    hasError = true;
}
if (!api.isFerrumInvokeError({ code: 'IPC_ORIGIN_DENIED', message: 'denied' }) ||
    api.isFerrumInvokeError({ code: 'UNKNOWN', message: 'bad' })) {
    console.error('Typed invoke error guard contract failed');
    hasError = true;
}

for (const [mod, methods] of Object.entries(manifest)) {
    const apiMod = api[mod];
    if (!apiMod) {
        console.error(`Module ${mod} is present in shim but completely missing in api!`);
        hasError = true;
        continue;
    }
    
    const apiMethods = [];
    for (const [key, val] of Object.entries(apiMod)) {
        if (typeof val === 'function') {
            apiMethods.push(key);
        } else if (typeof val === 'object' && val !== null) {
            for (const [subKey, subVal] of Object.entries(val)) {
                if (typeof subVal === 'function') {
                    apiMethods.push(key + '.' + subKey);
                }
            }
        }
    }
    
    const missingInApi = methods.filter(x => !apiMethods.includes(x));
    const missingInShim = apiMethods.filter(
        x => !methods.includes(x) && !packageOnlyMethods[mod]?.has(x)
    );

    if (missingInApi.length > 0 || missingInShim.length > 0) {
        console.error(`\nDrift detected in module: ${mod}`);
        if (missingInApi.length > 0) console.error(`  Present in shim but missing in api: ${missingInApi.join(', ')}`);
        if (missingInShim.length > 0) console.error(`  Present in api but missing in shim: ${missingInShim.join(', ')}`);
        hasError = true;
    }
}

// Verify that the TypeScript API doesn't expose any extra modules not implemented by the underlying shim
for (const mod of Object.keys(api)) {
    if (mod === 'FerrumInvokeErrorCode' || mod === 'isFerrumInvokeError') continue;
    if (!manifest[mod]) {
        console.error(`\nModule ${mod} is present in api but missing in shim!`);
        hasError = true;
    }
}

verifyDialogOptionMapping().then(() => verifyInvokeTransport()).then(() => {
    if (hasError) {
        console.error("\nDrift tests failed! Packages are not single-sourced.");
        process.exit(1);
    }
    console.log("\nSuccess: No drift detected between shim.js and api package.");
}).catch((error) => {
    console.error("Shim contract validation failed:", error);
    process.exit(1);
});
