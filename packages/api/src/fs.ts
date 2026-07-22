export function watch(path: string, recursive?: boolean): Promise<any> { return window.ferrum.fs.watch(path, recursive); }
export function unwatch(id: string): Promise<any> { return window.ferrum.fs.unwatch(id); }
export function onChange(id: string, cb: (e: any) => void): () => void { return window.ferrum.fs.onChange(id, cb); }
