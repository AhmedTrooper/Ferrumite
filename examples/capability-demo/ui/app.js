// Capability-demo main-window bridge.
// Assumes `window.ferrum.invoke` is injected by `packages/api/shim.js`
// (see `ferrum-bridge-contract` for the cross-check that catches drift).
//
// Every invoke below corresponds to a Rust handler in
// `examples/capability-demo/src/main.rs`:
//   - greet              (ungated)
//   - read_demo_file     (gated on `demo:fs-read`)
//   - updater_dry_run    (gated on `demo:updater-check`)
//   - window:create      (gated on `window:create`)
//   - window:close       (gated on `window:close`)

(function() {
    'use strict';

    // ── IPC helper ───────────────────────────────────────────────────────
    // Wraps invoke so we can render denied / error states consistently.
    async function ipc(cmd, args) {
        try {
            const res = await window.ferrum.invoke(cmd, args || {});
            return { ok: true, value: res };
        } catch (err) {
            // The shim rejects with `{ message, code? }` on permission
            // denial or handler error. We surface both as plain text.
            const msg = (err && err.message) || JSON.stringify(err);
            const denied = msg.toLowerCase().includes('permission denied');
            return { ok: false, denied: denied, message: msg };
        }
    }

    function showResult(el, kind, payload) {
        el.classList.remove('ok', 'denied', 'error');
        if (kind) el.classList.add(kind);
        if (typeof payload === 'string') {
            el.textContent = payload;
        } else {
            el.textContent = JSON.stringify(payload, null, 2);
        }
    }

    // ── 1) Ungated greet ─────────────────────────────────────────────────
    const greetForm = document.getElementById('greet-form');
    const greetInput = document.getElementById('greet-input');
    const greetOut = document.getElementById('greet-out');
    greetForm.addEventListener('submit', async (e) => {
        e.preventDefault();
        const name = greetInput.value.trim() || 'stranger';
        greetOut.textContent = 'Calling greet…';
        const res = await ipc('greet', { name });
        if (res.ok) {
            showResult(greetOut, 'ok', res.value);
        } else {
            showResult(greetOut, 'error', `greet failed: ${res.message}`);
        }
    });

    // ── 2) Capability-gated read ─────────────────────────────────────────
    const fsForm = document.getElementById('fs-form');
    const fsInput = document.getElementById('fs-input');
    const fsOut = document.getElementById('fs-out');
    fsForm.addEventListener('submit', async (e) => {
        e.preventDefault();
        const path = fsInput.value.trim();
        if (!path) return;
        fsOut.textContent = 'Calling read_demo_file…';
        const res = await ipc('read_demo_file', { path });
        if (res.ok) {
            showResult(fsOut, 'ok', res.value);
        } else if (res.denied) {
            showResult(fsOut, 'denied',
                `Permission denied: demo:fs-read\n\n` +
                `Add { "identifier": "demo:fs-read" } to ferrum.config.json\n` +
                `permissions.rules to grant this. The handler did not run.`);
        } else {
            showResult(fsOut, 'error', `read_demo_file error: ${res.message}`);
        }
    });

    // ── 3) Capability-gated updater dry-run ──────────────────────────────
    const updaterBtn = document.getElementById('updater-btn');
    const updaterOut = document.getElementById('updater-out');
    updaterBtn.addEventListener('click', async () => {
        updaterOut.textContent = 'Calling updater_dry_run…';
        const res = await ipc('updater_dry_run');
        if (res.ok) {
            showResult(updaterOut, 'ok', res.value);
        } else if (res.denied) {
            showResult(updaterOut, 'denied',
                `Permission denied: demo:updater-check`);
        } else {
            showResult(updaterOut, 'error', `updater error: ${res.message}`);
        }
    });

    // ── 4) Multi-window ──────────────────────────────────────────────────
    const openBtn = document.getElementById('open-settings');
    const closeBtn = document.getElementById('close-settings');
    const statusEl = document.querySelector('#window-status span');
    let settingsOpen = false;

    function setStatus(text) { statusEl.textContent = text; }

    openBtn.addEventListener('click', async () => {
        openBtn.disabled = true;
        const res = await ipc('window:create', {
            label: 'settings',
            title: 'Capability Demo - Settings',
            width: 480,
            height: 420,
        });
        if (res.ok) {
            settingsOpen = true;
            setStatus(`open (label: ${res.value})`);
        } else if (res.denied) {
            setStatus('denied (needs window:create permission)');
        } else {
            setStatus(`error: ${res.message}`);
        }
        openBtn.disabled = false;
    });

    closeBtn.addEventListener('click', async () => {
        if (!settingsOpen) return;
        const res = await ipc('window:close', { label: 'settings' });
        if (res.ok || res.denied === false) {
            settingsOpen = false;
            setStatus('idle');
        } else {
            setStatus(`error: ${res.message}`);
        }
    });

    // ── Titlebar buttons ────────────────────────────────────────────────
    // data-ferrum-cmd maps a button to a window:* invoke. The shim's
    // `verify_generic_permission` check covers the permission gate.
    document.querySelectorAll('[data-ferrum-cmd]').forEach((btn) => {
        btn.addEventListener('click', () => {
            const cmd = btn.dataset.ferrumCmd;
            window.ferrum.invoke(cmd, {}).catch((err) => {
                console.warn(`${cmd} failed:`, err);
            });
        });
    });

    // Drag support: clicking the titlebar (not its buttons) asks the
    // framework to drag the window. Real desktop shells handle this
    // natively via `window:drag`.
    const titlebar = document.querySelector('.titlebar');
    titlebar.addEventListener('mousedown', (e) => {
        if (e.target.closest('.titlebar-btn')) return;
        window.ferrum.invoke('window:drag', {}).catch(() => {});
    });

    // ── Listen for window:destroyed so we update the indicator ──────────
    if (window.ferrum.listen) {
        window.ferrum.listen('window:destroyed', (payload) => {
            if (payload && payload.label === 'settings') {
                settingsOpen = false;
                setStatus('idle');
            }
        });
    }
})();
