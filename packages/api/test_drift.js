const fs = require('fs');
const path = require('path');
const vm = require('vm');

const shimCode = fs.readFileSync(path.join(__dirname, 'shim.js'), 'utf8');

// Set up a mock browser environment to safely evaluate the shim.js code in an isolated V8 context
const context = {
    document: {
        createElement: () => ({ setAttribute: () => {}, textContent: '' }),
        head: { appendChild: () => {} },
        documentElement: { appendChild: () => {} }
    },
    window: { 
        addEventListener: () => {},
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
    const missingInShim = apiMethods.filter(x => !methods.includes(x));

    if (missingInApi.length > 0 || missingInShim.length > 0) {
        console.error(`\nDrift detected in module: ${mod}`);
        if (missingInApi.length > 0) console.error(`  Present in shim but missing in api: ${missingInApi.join(', ')}`);
        if (missingInShim.length > 0) console.error(`  Present in api but missing in shim: ${missingInShim.join(', ')}`);
        hasError = true;
    }
}

// Verify that the TypeScript API doesn't expose any extra modules not implemented by the underlying shim
for (const mod of Object.keys(api)) {
    if (!manifest[mod]) {
        console.error(`\nModule ${mod} is present in api but missing in shim!`);
        hasError = true;
    }
}

if (hasError) {
    console.error("\nDrift tests failed! Packages are not single-sourced.");
    process.exit(1);
} else {
    console.log("\nSuccess: No drift detected between shim.js and api package.");
}
