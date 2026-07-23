const fs = require('fs');
const path = require('path');
const vm = require('vm');

const shimCode = fs.readFileSync(path.join(__dirname, 'shim.js'), 'utf8');

// Mock browser environment for shim evaluation
const context = { 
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

// Generate manifest from shim
const manifest = {};
for (const [mod, methods] of Object.entries(shimFerrum)) {
    if (typeof methods === 'object' && methods !== null) {
        manifest[mod] = [];
        for (const [func, val] of Object.entries(methods)) {
            if (typeof val === 'function' && !func.startsWith('_')) {
                manifest[mod].push(func);
            } else if (typeof val === 'object' && val !== null && !func.startsWith('_')) {
                // handle nested objects like os.notification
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

// Now load the api package and compare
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

// Check if api exports modules that shim does not have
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
