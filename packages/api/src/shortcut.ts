export function registerGlobal(accelerator: string, id: string): Promise<unknown> { return window.ferrum.shortcut.registerGlobal(accelerator, id); }
export function unregisterGlobal(id: string): Promise<unknown> { return window.ferrum.shortcut.unregisterGlobal(id); }
export function onGlobalShortcut(cb: (e: unknown) => void): () => void { return window.ferrum.shortcut.onGlobalShortcut(cb); }
