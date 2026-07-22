export function create(config?: any): Promise<any> { return window.ferrum.window.create(config); }
export function close(label?: string): Promise<any> { return window.ferrum.window.close(label); }
export function confirmClose(label?: string, confirm?: boolean): Promise<any> { return window.ferrum.window.confirmClose(label, confirm); }
export function destroy(label?: string): Promise<any> { return window.ferrum.window.destroy(label); }
export function goBack(label?: string): Promise<any> { return window.ferrum.window.goBack(label); }
export function goForward(label?: string): Promise<any> { return window.ferrum.window.goForward(label); }
export function reload(label?: string): Promise<any> { return window.ferrum.window.reload(label); }
export function onEvent(name: string, cb: (e: any) => void): () => void { return window.ferrum.window.onEvent(name, cb); }
