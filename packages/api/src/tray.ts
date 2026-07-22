export function init(): Promise<any> { return window.ferrum.tray.init(); }
export function onTrayClick(cb: (e: any) => void): () => void { return window.ferrum.tray.onTrayClick(cb); }
export function setTooltip(tooltip: string): Promise<any> { return window.ferrum.tray.setTooltip(tooltip); }
export function setIcon(rgbaBase64: string, size?: number): Promise<any> { return window.ferrum.tray.setIcon(rgbaBase64, size); }
export function setMenu(items: any[]): Promise<any> { return window.ferrum.tray.setMenu(items); }
