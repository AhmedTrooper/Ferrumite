export function registerGlobal(accelerator: string, id: string): Promise<any> { return window.ferrum.shortcut.registerGlobal(accelerator, id); }
export function unregisterGlobal(id: string): Promise<any> { return window.ferrum.shortcut.unregisterGlobal(id); }
export function onGlobalShortcut(cb: (e: any) => void): () => void { return window.ferrum.shortcut.onGlobalShortcut(cb); }
