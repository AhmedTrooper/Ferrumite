export function openUrl(url: string): Promise<unknown> { return window.ferrum.shell.openUrl(url); }
export function openPath(path: string): Promise<unknown> { return window.ferrum.shell.openPath(path); }
export function showInFolder(path: string): Promise<unknown> { return window.ferrum.shell.showInFolder(path); }
