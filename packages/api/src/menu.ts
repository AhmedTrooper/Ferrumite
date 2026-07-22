export function set(items: any[]): Promise<any> { return window.ferrum.menu.set(items); }
export function onClick(cb: (e: any) => void): () => void { return window.ferrum.menu.onClick(cb); }
