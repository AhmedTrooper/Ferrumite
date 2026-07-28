// Minimal example IPC bridge — assumes the Ferrumite shim has injected
// `window.ferrum.invoke`. See `packages/api/shim.js` for the runtime contract.
const form = document.getElementById('greet-form');
const input = document.getElementById('name-input');
const out = document.getElementById('response');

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