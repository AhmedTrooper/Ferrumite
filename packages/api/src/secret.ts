export function get(key: string): Promise<unknown> { return window.ferrum.secret.get(key); }
export function set(key: string, value: string): Promise<unknown> { return window.ferrum.secret.set(key, value); }
export function remove(key: string): Promise<unknown> { return window.ferrum.secret.delete(key); }
