export function watch(path: string, recursive?: boolean): Promise<unknown> { return window.ferrum.fs.watch(path, recursive); }
export function unwatch(id: string): Promise<unknown> { return window.ferrum.fs.unwatch(id); }
export function onChange(id: string, cb: (e: unknown) => void): () => void { return window.ferrum.fs.onChange(id, cb); }
