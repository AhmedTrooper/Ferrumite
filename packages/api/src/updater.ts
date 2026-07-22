export function check(opts?: any): Promise<any> { return window.ferrum.updater.check(opts); }
export function download(manifest?: any, strategy?: string): Promise<any> { return window.ferrum.updater.download(manifest, strategy); }
export function applyNow(strategy?: string): Promise<any> { return window.ferrum.updater.applyNow(strategy); }
export function cancel(): Promise<any> { return window.ferrum.updater.cancel(); }
export function getCurrentVersion(): string { return window.ferrum.updater.getCurrentVersion(); }
export function onAvailable(cb: (e: any) => void): () => void { return window.ferrum.updater.onAvailable(cb); }
export function onProgress(cb: (e: any) => void): () => void { return window.ferrum.updater.onProgress(cb); }
export function onApplied(cb: (e: any) => void): () => void { return window.ferrum.updater.onApplied(cb); }
export function onRolledBack(cb: (e: any) => void): () => void { return window.ferrum.updater.onRolledBack(cb); }
export function onFailed(cb: (e: any) => void): () => void { return window.ferrum.updater.onFailed(cb); }
