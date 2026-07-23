export function check(opts?: unknown): Promise<unknown> { return window.ferrum.updater.check(opts); }
export function download(manifest?: unknown, strategy?: string): Promise<unknown> { return window.ferrum.updater.download(manifest, strategy); }
export function applyNow(strategy?: string): Promise<unknown> { return window.ferrum.updater.applyNow(strategy); }
export function cancel(): Promise<unknown> { return window.ferrum.updater.cancel(); }
export function getCurrentVersion(): string { return window.ferrum.updater.getCurrentVersion(); }
export function onAvailable(cb: (e: unknown) => void): () => void { return window.ferrum.updater.onAvailable(cb); }
export function onProgress(cb: (e: unknown) => void): () => void { return window.ferrum.updater.onProgress(cb); }
export function onApplied(cb: (e: unknown) => void): () => void { return window.ferrum.updater.onApplied(cb); }
export function onRolledBack(cb: (e: unknown) => void): () => void { return window.ferrum.updater.onRolledBack(cb); }
export function onFailed(cb: (e: unknown) => void): () => void { return window.ferrum.updater.onFailed(cb); }
