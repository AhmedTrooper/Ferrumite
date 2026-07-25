/**
 * @ferrumite/api — `os` namespace.
 *
 * P-38: every dialog option/response is strictly typed. The shapes
 * mirror the Rust types in `crates/ferrum-os/src/dialogs.rs` and the
 * IPC structs in `crates/ferrum-ipc-protocol/src/messages.rs`
 * (specifically `DialogFilter`, `DialogOpenFileRequest`,
 * `DialogSaveFileRequest`, `DialogMessageRequest`,
 * `DialogMessageResponse`). Field names follow camelCase on the JS
 * side; the shim translates to the snake_case wire format.
 *
 * Cross-platform: the same TypeScript types work for Windows, macOS,
 * and Linux. Some features (e.g. message-dialog default / cancel
 * button indices) are advisory on platforms whose native dialog
 * doesn't expose the same knobs — see `MessageOptions` doc comments.
 */

// ─────────────────────────────────────────────────────────────────
// Dialog filter (name + extensions list).
// ─────────────────────────────────────────────────────────────────

/**
 * A single file-type filter entry shown in the dialog's
 * "type-of-file" dropdown. `extensions` are bare suffixes
 * (`"rs"`, `"toml"`); the leading dot is optional and normalised
 * server-side.
 */
export interface DialogFilter {
  /** Human-readable filter name (e.g. "Rust source"). */
  name: string;
  /** Bare extensions, e.g. `["rs", "toml"]`. */
  extensions: string[];
}

// ─────────────────────────────────────────────────────────────────
// Open file / folder option shapes.
// ─────────────────────────────────────────────────────────────────

/**
 * Options for `os.dialog.openFile` and `os.dialog.openFiles`.
 *
 * `multiple` is implicit — the shim sets it from the called method
 * (single vs. multi-select), so callers don't pass it.
 */
export interface OpenFileOptions {
  /** Dialog window title. Falls back to a sensible app default. */
  title?: string;
  /** Directory the dialog opens at. */
  initialDirectory?: string;
  /** Pre-populated file-name field. */
  initialFileName?: string;
  /** Type-of-file filters. */
  filters?: DialogFilter[];
}

/** Options for `os.dialog.openFolder`. */
export interface OpenFolderOptions {
  title?: string;
  initialDirectory?: string;
}

// ─────────────────────────────────────────────────────────────────
// Save file option shape.
// ─────────────────────────────────────────────────────────────────

/**
 * Options for `os.dialog.saveFile`.
 *
 * `defaultExtension` is appended to the chosen file name when no
 * extension is supplied (e.g. the user types `report` and the dialog
 * yields `report.txt`).
 */
export interface SaveFileOptions {
  title?: string;
  initialDirectory?: string;
  initialFileName?: string;
  filters?: DialogFilter[];
  defaultExtension?: string;
}

// ─────────────────────────────────────────────────────────────────
// Message dialog option / response shapes.
// ─────────────────────────────────────────────────────────────────

/** Cross-platform message level. Maps to `DialogLevel` on the wire. */
export type MessageLevel = 'info' | 'warning' | 'error';

/** Buttons + indices for the message dialog. */
export interface MessageOptions {
  /** Dialog window title. */
  title?: string;
  /** Required: the message body. */
  message: string;
  /** `None` is treated as `info`. */
  level?: MessageLevel;
  /**
   * Button labels shown left-to-right. An empty array shows the
   * platform default (`OK`). Up to two custom labels are passed
   * through to the native dialog verbatim; a third label falls
   * back to the platform default.
   */
  buttons?: string[];
  /**
   * Index (into `buttons`) of the default button. Advisory on
   * platforms whose native dialog doesn't expose a default-button
   * API — the call still succeeds; the index is logged.
   */
  defaultButton?: number;
  /** Same as `defaultButton`, but for the cancel button. */
  cancelButton?: number;
}

/**
 * What the user clicked.
 *
 * - `'ok'` — the platform default OK button.
 * - `'cancel'` — Esc / window close.
 * - `{ custom: string }` — a non-default button; `custom` is the
 *   button label the user clicked.
 */
export type MessageResponse =
  | 'ok'
  | 'cancel'
  | { custom: string };

/** What the user chose in a file / folder dialog. */
export type DialogPathResult = string | null;

/** What the user chose in a multi-file / multi-folder dialog. */
export type DialogPathsResult = string[] | null;

// ─────────────────────────────────────────────────────────────────
// Notification (kept typed here for symmetry — adjacent to dialog).
// ─────────────────────────────────────────────────────────────────

/** Cross-platform notification shape. */
export interface NotificationSpec {
  /** Required: notification body. */
  body: string;
  /** Optional title. */
  title?: string;
  /** Optional icon URL or `app://` reference. */
  icon?: string;
  /** Free-form channel tag (overrides "replace" semantics). */
  tag?: string;
  /** Auto-dismiss after this many ms. Omit for platform default. */
  timeoutMs?: number;
}

// ─────────────────────────────────────────────────────────────────
// Concrete exports — preserve the original shim shape so existing
// JS callers keep working. Each function is strictly typed; passing
// a malformed option object is a compile-time error.
// ─────────────────────────────────────────────────────────────────

export const notification = {
  /** Send a desktop notification. Resolves when the platform has accepted it. */
  send: (spec: NotificationSpec) =>
    window.ferrum.os.notification.send(spec) as Promise<void>,
  /** Cancel a previously-sent notification by id. */
  cancel: (id: string) => window.ferrum.os.notification.cancel(id) as Promise<void>,
  /** Subscribe to notification click / dismiss events. */
  onEvent: (cb: (e: unknown) => void) =>
    window.ferrum.os.notification.onEvent(cb),
};

export const dialog = {
  /**
   * Show an open-file dialog. Resolves to the chosen absolute path
   * as a string, or `null` if the user cancelled.
   */
  openFile: (opts?: OpenFileOptions) =>
    window.ferrum.os.dialog.openFile(opts) as Promise<DialogPathResult>,

  /**
   * Show a multi-select open-file dialog. Resolves to the chosen
   * absolute paths, or `null` if the user cancelled.
   */
  openFiles: (opts?: OpenFileOptions) =>
    window.ferrum.os.dialog.openFiles(opts) as Promise<DialogPathsResult>,

  /**
   * Show a folder-picker dialog. Resolves to the chosen absolute
   * path as a string, or `null` if the user cancelled.
   */
  openFolder: (opts?: OpenFolderOptions) =>
    window.ferrum.os.dialog.openFolder(opts) as Promise<DialogPathResult>,

  /**
   * Show a save-file dialog. Resolves to the chosen absolute path
   * as a string, or `null` if the user cancelled.
   */
  saveFile: (opts?: SaveFileOptions) =>
    window.ferrum.os.dialog.saveFile(opts) as Promise<DialogPathResult>,

  /**
   * Show a message box. Resolves to a {@link MessageResponse}
   * describing the user's choice. Throws if the message body is
   * empty.
   */
  message: (opts: MessageOptions) =>
    window.ferrum.os.dialog.message(opts) as Promise<MessageResponse>,
};

// ─────────────────────────────────────────────────────────────────
// Clipboard + shell — kept untyped in P-38 scope; the OS P-38
// fix targets the dialog family per the spec. Clipboard and shell
// are not in the Done-when list.
// ─────────────────────────────────────────────────────────────────

export const clipboard = {
  readText: () => window.ferrum.os.clipboard.readText() as Promise<string>,
  writeText: (val: string) =>
    window.ferrum.os.clipboard.writeText(val) as Promise<void>,
  clearText: () => window.ferrum.os.clipboard.clearText() as Promise<void>,
  readImage: () => window.ferrum.os.clipboard.readImage() as Promise<unknown>,
  writeImage: (img: unknown) =>
    window.ferrum.os.clipboard.writeImage(img) as Promise<void>,
};

export const shell = {
  openUrl: (url: string) =>
    window.ferrum.os.shell.openUrl(url) as Promise<void>,
  openPath: (path: string) =>
    window.ferrum.os.shell.openPath(path) as Promise<void>,
  showInFolder: (path: string) =>
    window.ferrum.os.shell.showInFolder(path) as Promise<void>,
};
