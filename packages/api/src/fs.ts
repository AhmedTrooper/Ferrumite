/**
 * @ferrumite/api — `fs` namespace.
 *
 * Node `fs` parity for read, write, stat, list, and mutation operations.
 * operations. Every method is strictly typed: paths are `string`,
 * binary payloads are `Uint8Array`, results are explicitly shaped
 * (`Promise<FsStat>`, etc.) — never `unknown`. Mutations are gated
 * server-side via the `fs:write` permission; reads via `fs:read`.
 *
 * The shim lives in `packages/api/shim.js` and translates the typed
 * JS calls into raw `fs:*` invoke channels; each invoke reaches
 * `register_fs_commands` in `crates/ferrum-core/src/lib.rs` where the
 * enforcer checks the path scope before touching the filesystem.
 */

// ─────────────────────────────────────────────────────────────────
// Response shapes — what the Rust host returns. Keep these in sync
// with the `serde_json::json!` payloads in `register_fs_commands`.
// ─────────────────────────────────────────────────────────────────

/** Returned by `stat()`. */
export interface FsStat {
  ok: true;
  stat: {
    path: string;
    is_dir: boolean;
    is_file: boolean;
    size: number;
  };
}

/** A single directory entry returned by `readDir()`. */
export interface FsDirEntry {
  name: string;
  path: string;
  is_dir: boolean;
  is_file: boolean;
  size: number;
}

/** Returned by `readDir()`. */
export interface FsDirListing {
  ok: true;
  entries: FsDirEntry[];
}

/** Returned by `watch()`. */
export interface FsWatchHandle {
  ok: { id: string };
}

/** Payload that flows through `onChange` callbacks. */
export interface FsChangeEvent {
  id: string;
  path: string;
  kind: 'created' | 'modified' | 'removed' | 'any';
}

// ─────────────────────────────────────────────────────────────────
// Public typed namespace. Mirrors Node `fs` (subset) so existing
// JS code can drop in with minimal changes.
// ─────────────────────────────────────────────────────────────────

export interface ReadTextResult {
  ok: true;
  body: string;
}

export interface WriteResult {
  ok: true;
}

export interface CopyResult {
  ok: true;
  bytes: number;
}

export interface ExistsResult {
  ok: true;
  exists: boolean;
}

/** Generic { ok: true } / { err: string } enforcer or FS error. */
export type FsAck = WriteResult | { err: string };

/** Read a UTF-8 text file. Returns `{ ok, body }` on success. */
export function readText(path: string): Promise<ReadTextResult> {
  return window.ferrum.fs.readText(path) as Promise<ReadTextResult>;
}

/** Read a binary file. Returns a `Uint8Array` on success or `null`
 *  if the host returns an error envelope. */
export function readBytes(path: string): Promise<Uint8Array | null> {
  return window.ferrum.fs.readBytes(path) as Promise<Uint8Array | null>;
}

/** Write a UTF-8 text file. Creates parent directories if needed. */
export function writeText(path: string, content: string): Promise<FsAck> {
  return window.ferrum.fs.writeText(path, content) as Promise<FsAck>;
}

/** Write a binary file (accepts `Uint8Array` or base64 string). */
export function writeBytes(path: string, bytes: Uint8Array | string): Promise<FsAck> {
  return window.ferrum.fs.writeBytes(path, bytes) as Promise<FsAck>;
}

/** Look up file metadata. */
export function stat(path: string): Promise<FsStat | { err: string }> {
  return window.ferrum.fs.stat(path) as Promise<FsStat | { err: string }>;
}

/** List a directory. */
export function readDir(path: string): Promise<FsDirListing | { err: string }> {
  return window.ferrum.fs.readDir(path) as Promise<FsDirListing | { err: string }>;
}

/** Boolean-friendly existence check. Returns `true` when the path
 *  exists and `fs:read` permits probing it. */
export function exists(path: string): Promise<boolean> {
  return window.ferrum.fs.exists(path) as Promise<boolean>;
}

/** Create a directory (recursively). */
export function mkdir(path: string): Promise<FsAck> {
  return window.ferrum.fs.mkdir(path) as Promise<FsAck>;
}

/** Remove a file or directory. */
export function remove(path: string): Promise<FsAck> {
  return window.ferrum.fs.remove(path) as Promise<FsAck>;
}

/** Rename / move a file. */
export function rename(from: string, to: string): Promise<FsAck> {
  return window.ferrum.fs.rename(from, to) as Promise<FsAck>;
}

/** Copy a file. Returns the number of bytes copied. */
export function copy(from: string, to: string): Promise<CopyResult | { err: string }> {
  return window.ferrum.fs.copy(from, to) as Promise<CopyResult | { err: string }>;
}

/** Begin watching a path. Resolves to a `FsWatchHandle`. */
/** The runtime bounds live watchers to 32 per application process. */
export function watch(path: string, recursive?: boolean): Promise<FsWatchHandle | { err: string }> {
  return window.ferrum.fs.watch(path, recursive) as Promise<FsWatchHandle | { err: string }>;
}

/** Stop watching by id. */
export function unwatch(id: string): Promise<FsAck> {
  return window.ferrum.fs.unwatch(id) as Promise<FsAck>;
}

/** Subscribe to per-id change events. Returns an unsubscribe fn. */
export function onChange(id: string, cb: (e: FsChangeEvent) => void): () => void {
  return window.ferrum.fs.onChange(id, cb as (e: unknown) => void);
}
