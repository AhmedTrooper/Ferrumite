/**
 * packages/api/src/fs_os_types_test.ts
 *
 * P-39 compile-time guarantee for the typed `fs` / `os.info` / `os.env`
 * surface added alongside the Node-parity work.
 *
 * Like `os_types_test.ts`, this file is **never executed** — it exists
 * to make `bunx tsc --noEmit` fail loudly if any of the typed
 * wrappers regress into `unknown` / `any`. Each `@ts-expect-error`
 * line pins one invariant.
 */

import * as fs from './fs';
import * as os from './os';

// ─── fs.readBytes returns Uint8Array | null, not unknown ──────────
async function p39_fs_runtime_smoke(): Promise<void> {
  const text = await fs.readText('/tmp/example.txt');
  // `body` is a string.
  const _: string = text.body;

  const bytes = await fs.readBytes('/tmp/example.bin');
  // `bytes` is `Uint8Array | null`.
  if (bytes !== null) {
    const __: Uint8Array = bytes;
    void __;
  }

  await fs.writeText('/tmp/example.txt', 'hello');
  await fs.writeBytes('/tmp/example.bin', new Uint8Array([1, 2, 3]));

  const stat = await fs.stat('/tmp/example.txt');
  if ('ok' in stat && stat.ok) {
    const sz: number = stat.stat.size;
    const isDir: boolean = stat.stat.is_dir;
    void sz; void isDir;
  }

  const dir = await fs.readDir('/tmp');
  if ('ok' in dir && dir.ok) {
    const first = dir.entries[0];
    const ___: string = first.name;
    const ____: string = first.path;
    void ___; void ____;
  }

  const e: boolean = await fs.exists('/tmp');
  void e;

  await fs.mkdir('/tmp/new-dir');
  await fs.remove('/tmp/example.txt');
  await fs.rename('/tmp/a', '/tmp/b');
  const copied = await fs.copy('/tmp/a', '/tmp/b');
  if ('ok' in copied && copied.ok) {
    const n: number = copied.bytes;
    void n;
  }

  const handle = await fs.watch('/tmp', true);
  if ('ok' in handle && handle.ok) {
    const id: string = handle.ok.id;
    void id;
  }
  await fs.unwatch('00000000-0000-0000-0000-000000000000');

  const off = fs.onChange('00000000-0000-0000-0000-000000000000', (ev) => {
    const k: 'created' | 'modified' | 'removed' | 'any' = ev.kind;
    void k;
  });
  off();
}
void p39_fs_runtime_smoke;

// ─── os.info methods ─────────────────────────────────────────────
async function p39_os_info_runtime_smoke(): Promise<void> {
  const platform = await os.info.platform();
  // `platform` is a string — no `unknown` leaks.
  const _: string = platform.platform;

  const arch = await os.info.arch();
  const __: string = arch.arch;

  const t = await os.info.type();
  const ___: string = t.type;

  const release = await os.info.release();
  const ____: string = release.release;

  const hostname = await os.info.hostname();
  const _____: string = hostname.hostname;

  const home = await os.info.homedir();
  const ______: string = home.homedir;

  const tmp = await os.info.tmpdir();
  const _______: string = tmp.tmpdir;

  const cpus = await os.info.cpus();
  const c: number = cpus.cpus;
  const m: string = cpus.model;

  const tot = await os.info.totalmem();
  const tb: number = tot.total_bytes;

  const free = await os.info.freemem();
  const fb: number = free.free_bytes;

  const up = await os.info.uptime();
  const us: number = up.uptime_secs;

  void _; void __; void ___; void ____; void _____; void ______;
  void _______; void c; void m; void tb; void fb; void us;
}
void p39_os_info_runtime_smoke;

// ─── os.env.read ──────────────────────────────────────────────────
async function p39_os_env_runtime_smoke(): Promise<void> {
  const r = await os.env.read('PATH');
  if ('ok' in r && r.ok) {
    const n: string = r.name;
    const v: string | null = r.value;
    void n; void v;
  }
}
void p39_os_env_runtime_smoke;

// ─── Strictness invariants (pin with @ts-expect-error) ───────────
//
// These each capture a regression we DON'T want: TS accepting the
// wrong shape. They MUST stay in this file — if any future refactor
// "relaxes" the types, the corresponding @ts-expect-error will turn
// into an unused-directive error and `tsc --noEmit` will fail.

// @ts-expect-error P-39: readText takes string, not number.
fs.readText(42);
// @ts-expect-error P-39: writeBytes accepts Uint8Array | string, not number.
fs.writeBytes('/tmp/x', 123);
// @ts-expect-error P-39: exists returns Promise<boolean>, not Promise<string>.
const _badExists: Promise<string> = fs.exists('/tmp');
// @ts-expect-error P-39: info.cpus is a Promise, not synchronous.
const _badCpus = os.info.cpus().cpus;
// @ts-expect-error P-39: env.read requires a string name.
os.env.read(undefined);
void _badExists;
void _badCpus;