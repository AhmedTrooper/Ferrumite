export function spawn(spec?: unknown): Promise<unknown> { return window.ferrum.process.spawn(spec); }
export function list(): Promise<unknown> { return window.ferrum.process.list(); }
export function get(id: string): Promise<unknown> { return window.ferrum.process.get(id); }
export function kill(id: string, signal?: string): Promise<unknown> { return window.ferrum.process.kill(id, signal); }
export function killTree(id: string, graceMs?: number): Promise<unknown> { return window.ferrum.process.killTree(id, graceMs); }
export function shutdownAll(graceMs?: number): Promise<unknown> { return window.ferrum.process.shutdownAll(graceMs); }
export function onEvent(name: string, cb: (e: unknown) => void): () => void { return window.ferrum.process.onEvent(name, cb); }
export function onSpawned(cb: (e: unknown) => void): () => void { return window.ferrum.process.onSpawned(cb); }
export function onExited(cb: (e: unknown) => void): () => void { return window.ferrum.process.onExited(cb); }
export function onKilled(cb: (e: unknown) => void): () => void { return window.ferrum.process.onKilled(cb); }
export function onFailed(cb: (e: unknown) => void): () => void { return window.ferrum.process.onFailed(cb); }
export function onStdout(cb: (e: unknown) => void): () => void { return window.ferrum.process.onStdout(cb); }
export function onStderr(cb: (e: unknown) => void): () => void { return window.ferrum.process.onStderr(cb); }
export function onStdoutChunk(cb: (e: unknown) => void): () => void { return window.ferrum.process.onStdoutChunk(cb); }
export function onStderrChunk(cb: (e: unknown) => void): () => void { return window.ferrum.process.onStderrChunk(cb); }
export function getTrimmed(bytes: Uint8Array | string): string { return window.ferrum.process.getTrimmed(bytes); }
