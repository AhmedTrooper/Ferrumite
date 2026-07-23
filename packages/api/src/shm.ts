export function alloc(byteLen: number, opts?: unknown): Promise<unknown> { return window.ferrum.shm.alloc(byteLen, opts); }
export function attach(id: string): Promise<unknown> { return window.ferrum.shm.attach(id); }
export function write(id: string, offset: number, bytes: Uint8Array | string): Promise<unknown> { return window.ferrum.shm.write(id, offset, bytes); }
export function read(id: string, offset: number, len: number): Promise<Uint8Array | null> { return window.ferrum.shm.read(id, offset, len); }
export function free(id: string): Promise<unknown> { return window.ferrum.shm.free(id); }
export function share(id: string): Promise<unknown> { return window.ferrum.shm.share(id); }
