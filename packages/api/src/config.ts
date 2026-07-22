export function get(scope: string, path: string, label?: string): Promise<any> { return window.ferrum.config.get(scope, path, label); }
export function set(scope: string, path: string, value: any, label?: string): Promise<any> { return window.ferrum.config.set(scope, path, value, label); }
export function remove(scope: string, path: string, label?: string): Promise<any> { return window.ferrum.config.remove(scope, path, label); }
export function reset(scope: string, label?: string): Promise<any> { return window.ferrum.config.reset(scope, label); }
export function onChange(cb: (e: any) => void, scopeFilter?: string, pathFilter?: string): () => void { return window.ferrum.config.onChange(cb, scopeFilter, pathFilter); }
