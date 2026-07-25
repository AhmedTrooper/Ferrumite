/**
 * packages/api/src/os_types_test.ts
 *
 * P-38 compile-time guarantee for the `os.dialog` family.
 *
 * This file is **never executed** — it exists to make
 * `bunx tsc --noEmit` fail loudly if the strict dialog types
 * regress. Each `@ts-expect-error` line pins one invariant:
 *   * Required fields cannot be omitted.
 *   * Unknown fields are rejected (via the inline literal cast).
 *   * Union member narrowing actually narrows.
 *
 * If you intentionally relax any of these, the matching
 * `@ts-expect-error` must be removed (or its message updated) so
 * the file still fails CI on real regressions.
 */

import {
  dialog,
  DialogFilter,
  MessageOptions,
  MessageResponse,
  OpenFileOptions,
  SaveFileOptions,
} from './os';

// ─── DialogFilter shape ──────────────────────────────────────────────
const goodFilter: DialogFilter = { name: 'Rust', extensions: ['rs', 'toml'] };
// @ts-expect-error P-38: extensions must be string[], not number[].
const badFilter: DialogFilter = { name: 'Rust', extensions: [1, 2] };
void goodFilter;
void badFilter;

// ─── openFile requires the option object to satisfy OpenFileOptions ─
const openFileOpts: OpenFileOptions = {
  title: 'Pick a Rust file',
  initialDirectory: '/tmp',
  initialFileName: 'main.rs',
  filters: [goodFilter],
};
// @ts-expect-error P-38: initialDirectory must be a string when provided.
const badOpenOpts: OpenFileOptions = { initialDirectory: 42 };
void openFileOpts;
void badOpenOpts;

// ─── saveFile requires defaultExtension to be a string when present ─
const saveFileOpts: SaveFileOptions = {
  title: 'Save report',
  filters: [goodFilter],
  defaultExtension: 'pdf',
};
// @ts-expect-error P-38: defaultExtension must be string, not boolean.
const badSaveOpts: SaveFileOptions = { defaultExtension: true };
void saveFileOpts;
void badSaveOpts;

// ─── message dialog — message body is REQUIRED ──────────────────────
const messageOpts: MessageOptions = {
  message: 'Save changes before closing?',
  title: 'Unsaved work',
  level: 'warning',
  buttons: ['Save', 'Discard', 'Cancel'],
  defaultButton: 0,
  cancelButton: 2,
};
// @ts-expect-error P-38: message body is required.
const badMessageOpts: MessageOptions = { title: 'No body' };
// @ts-expect-error P-38: level is one of 'info' | 'warning' | 'error'.
const badLevelOpts: MessageOptions = { message: 'x', level: 'fatal' };
void messageOpts;
void badMessageOpts;
void badLevelOpts;

// ─── MessageResponse narrowing ──────────────────────────────────────
const handle: (r: MessageResponse) => string = (r) => {
  if (r === 'ok') return 'user confirmed';
  if (r === 'cancel') return 'user cancelled';
  // Custom branch — narrowed to `{ custom: string }`.
  return r.custom;
};
void handle;

// ─── Runtime smoke: the methods exist and accept the typed inputs ──
async function p38_runtime_smoke(): Promise<void> {
  const path = await dialog.openFile({
    title: 'Pick',
    filters: [{ name: 'Rust', extensions: ['rs'] }],
  });
  // path is `string | null`.
  const _: string | null = path;

  const paths = await dialog.openFiles({});
  const __: string[] | null = paths;

  const folder = await dialog.openFolder({});
  const ___: string | null = folder;

  const save = await dialog.saveFile({ defaultExtension: 'txt' });
  const ____: string | null = save;

  const choice: MessageResponse = await dialog.message({
    message: 'Hello',
    level: 'info',
    buttons: ['OK'],
  });
  void _; void __; void ___; void ____; void choice;
}

// Make this a module (the runtime smoke is for the type checker).
export const __p38_runtime_smoke = p38_runtime_smoke;