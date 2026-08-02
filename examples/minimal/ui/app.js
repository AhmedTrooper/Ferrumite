// Minimal example IPC bridge — assumes the Ferrumite shim has injected
// `window.ferrum.invoke`. See `packages/api/shim.js` for the runtime contract.
const form = document.getElementById('greet-form');
const input = document.getElementById('name-input');
const out = document.getElementById('response');
const importButton = document.getElementById('import-file');
const pluginOut = document.getElementById('plugin-response');

form.addEventListener('submit', async (e) => {
    e.preventDefault();
    const name = input.value.trim();
    if (!name) return;
    out.textContent = 'Calling backend…';
    try {
        const res = await window.ferrum.invoke('greet', { name });
        out.textContent = JSON.stringify(res, null, 2);
    } catch (err) {
        out.textContent = 'IPC error: ' + (err.message || JSON.stringify(err));
    }
});

importButton.addEventListener('click', async () => {
    pluginOut.textContent = 'Opening native file dialog…';
    console.log('[minimal] opening native file dialog');
    try {
        const imported = await window.ferrum.plugin.importFile(
            'ferrum-plugin-fs',
            'imports/selected.txt'
        );
        if (!imported || imported.path === null) {
            pluginOut.textContent = 'File selection cancelled.';
            console.log('[minimal] file selection cancelled');
            return;
        }
        console.log('[minimal] file imported into WASM data directory', imported);
        pluginOut.textContent = 'Reading imported file in WASM…';
        const result = await window.ferrum.plugin.invoke('ferrum-plugin-fs', 'run', {
            operation: 'read_text',
            path: imported.path
        });
        pluginOut.textContent = JSON.stringify(result, null, 2);
        console.log('[minimal] WASM filesystem result', result);
    } catch (err) {
        pluginOut.textContent = 'Plugin error: ' + (err.message || JSON.stringify(err));
        console.error('[minimal] WASM filesystem error', err);
    }
});
