export function config(scope?: string, options?: any): Promise<any> { return window.ferrum.net.config(scope, options); }
export function setCallProxy(options?: any): Promise<any> { return window.ferrum.net.setCallProxy(options); }
export function fetch(url: string, options?: any): Promise<any> { return window.ferrum.net.fetch(url, options); }
export function onEvent(name: string, cb: (e: any) => void): () => void { return window.ferrum.net.onEvent(name, cb); }
export function onConfigChanged(cb: (e: any) => void): () => void { return window.ferrum.net.onConfigChanged(cb); }
