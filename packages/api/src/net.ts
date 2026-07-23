export function config(scope?: string, options?: unknown): Promise<unknown> { return window.ferrum.net.config(scope, options); }
export function setCallProxy(options?: unknown): Promise<unknown> { return window.ferrum.net.setCallProxy(options); }
export function onEvent(name: string, cb: (e: unknown) => void): () => void { return window.ferrum.net.onEvent(name, cb); }
export function onConfigChanged(cb: (e: unknown) => void): () => void { return window.ferrum.net.onConfigChanged(cb); }
