export function init(): Promise<unknown> { return window.ferrum.tray.init(); }
export function onTrayClick(cb: (e: unknown) => void): () => void { return window.ferrum.tray.onTrayClick(cb); }
export function setTooltip(tooltip: string): Promise<unknown> { return window.ferrum.tray.setTooltip(tooltip); }
export function setIcon(rgbaBase64: string, size?: number): Promise<unknown> { return window.ferrum.tray.setIcon(rgbaBase64, size); }
export function setMenu(items: unknown[]): Promise<unknown> { return window.ferrum.tray.setMenu(items); }
