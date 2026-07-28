export function create(config?: unknown): Promise<unknown> { return window.ferrum.window.create(config); }
export function close(label?: string): Promise<unknown> { return window.ferrum.window.close(label); }
export function confirmClose(label?: string, confirm?: boolean): Promise<unknown> { return window.ferrum.window.confirmClose(label, confirm); }
export function destroy(label?: string): Promise<unknown> { return window.ferrum.window.destroy(label); }
export function goBack(label?: string): Promise<unknown> { return window.ferrum.window.goBack(label); }
export function goForward(label?: string): Promise<unknown> { return window.ferrum.window.goForward(label); }
export function reload(label?: string): Promise<unknown> { return window.ferrum.window.reload(label); }
export function minimize(label?: string): Promise<unknown> { return window.ferrum.window.minimize(label); }
export function maximize(label?: string): Promise<unknown> { return window.ferrum.window.maximize(label); }
export function show(label?: string): Promise<unknown> { return window.ferrum.window.show(label); }
export function hide(label?: string): Promise<unknown> { return window.ferrum.window.hide(label); }
export function focus(label?: string): Promise<unknown> { return window.ferrum.window.focus(label); }
export function setTitle(title: string, label?: string): Promise<unknown> { return window.ferrum.window.setTitle(title, label); }
export function setResizable(resizable: boolean, label?: string): Promise<unknown> { return window.ferrum.window.setResizable(resizable, label); }
export function setDecorations(decorations: boolean, label?: string): Promise<unknown> { return window.ferrum.window.setDecorations(decorations, label); }
export function setFullscreen(fullscreen: boolean, label?: string): Promise<unknown> { return window.ferrum.window.setFullscreen(fullscreen, label); }
export function resize(width: number, height: number, label?: string): Promise<unknown> { return window.ferrum.window.resize(width, height, label); }
export function move(x: number, y: number, label?: string): Promise<unknown> { return window.ferrum.window.move(x, y, label); }
export function setMinSize(width: number, height: number, label?: string): Promise<unknown> { return window.ferrum.window.setMinSize(width, height, label); }
export function setMaxSize(width: number, height: number, label?: string): Promise<unknown> { return window.ferrum.window.setMaxSize(width, height, label); }
export function center(label?: string): Promise<unknown> { return window.ferrum.window.center(label); }
export function drag(label?: string): Promise<unknown> { return window.ferrum.window.drag(label); }
export function setVibrancy(material: string, label?: string): Promise<unknown> { return window.ferrum.window.setVibrancy(material, label); }
export function isVisible(label?: string): Promise<boolean> { return window.ferrum.window.isVisible(label) as Promise<boolean>; }
export function isMaximized(label?: string): Promise<boolean> { return window.ferrum.window.isMaximized(label) as Promise<boolean>; }
export function isMinimized(label?: string): Promise<boolean> { return window.ferrum.window.isMinimized(label) as Promise<boolean>; }
export function onEvent(name: string, cb: (e: unknown) => void): () => void { return window.ferrum.window.onEvent(name, cb); }
export function alwaysOnTop(always: boolean, label?: string): Promise<unknown> { return window.ferrum.window.alwaysOnTop(always, label); }
export function setIcon(opts: { path?: string, rgba?: number[], width?: number, height?: number }, label?: string): Promise<unknown> { return window.ferrum.window.setIcon(opts, label); }
export function setTheme(theme: 'light' | 'dark' | 'system' | null, label?: string): Promise<unknown> { return window.ferrum.window.setTheme(theme, label); }
export function getPosition(label?: string): Promise<{x: number, y: number}> { return window.ferrum.window.getPosition(label) as Promise<{x: number, y: number}>; }
export function getSize(label?: string): Promise<{width: number, height: number}> { return window.ferrum.window.getSize(label) as Promise<{width: number, height: number}>; }
