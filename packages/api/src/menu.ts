export function set(items: unknown[]): Promise<unknown> { return window.ferrum.menu.set(items); }
export function onClick(cb: (e: unknown) => void): () => void { return window.ferrum.menu.onClick(cb); }
