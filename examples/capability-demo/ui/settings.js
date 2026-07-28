// Settings window for the capability demo. Spawned lazily from the
// main window via `window:create`. Uses the same `window.ferrum.invoke`
// transport.

(function() {
    'use strict';

    async function ipc(cmd, args) {
        try {
            return { ok: true, value: await window.ferrum.invoke(cmd, args || {}) };
        } catch (err) {
            return {
                ok: false,
                denied: ((err && err.message) || '').toLowerCase().includes('permission denied'),
                message: (err && err.message) || JSON.stringify(err),
            };
        }
    }

    function showResult(el, kind, payload) {
        el.classList.remove('ok', 'denied', 'error');
        if (kind) el.classList.add(kind);
        el.textContent = typeof payload === 'string'
            ? payload
            : JSON.stringify(payload, null, 2);
    }

    // ── App info ─────────────────────────────────────────────────────────
    const refreshBtn = document.getElementById('refresh-info');
    const infoOut = document.getElementById('info-out');
    async function loadInfo() {
        const res = await ipc('app_info');
        if (res.ok) showResult(infoOut, 'ok', res.value);
        else showResult(infoOut, 'error', `app_info failed: ${res.message}`);
    }
    refreshBtn.addEventListener('click', loadInfo);
    loadInfo();

    // ── Close-self ───────────────────────────────────────────────────────
    document.getElementById('close-self').addEventListener('click', () => {
        window.ferrum.invoke('window:close', { label: 'settings' })
            .catch((err) => console.warn('close failed:', err));
    });

    // ── Titlebar buttons + drag ─────────────────────────────────────────
    document.querySelectorAll('[data-ferrum-cmd]').forEach((btn) => {
        btn.addEventListener('click', () => {
            const cmd = btn.dataset.ferrumCmd;
            window.ferrum.invoke(cmd, {}).catch(() => {});
        });
    });

    const titlebar = document.querySelector('.titlebar');
    titlebar.addEventListener('mousedown', (e) => {
        if (e.target.closest('.titlebar-btn')) return;
        window.ferrum.invoke('window:drag', {}).catch(() => {});
    });
})();
