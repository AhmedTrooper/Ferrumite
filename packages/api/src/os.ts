export const notification = {
  send: (spec?: unknown) => window.ferrum.os.notification.send(spec),
  cancel: (id: string) => window.ferrum.os.notification.cancel(id),
  onEvent: (cb: (e: unknown) => void) => window.ferrum.os.notification.onEvent(cb)
};
export const dialog = {
  openFile: (opts?: unknown) => window.ferrum.os.dialog.openFile(opts),
  openFiles: (opts?: unknown) => window.ferrum.os.dialog.openFiles(opts),
  openFolder: (opts?: unknown) => window.ferrum.os.dialog.openFolder(opts),
  saveFile: (opts?: unknown) => window.ferrum.os.dialog.saveFile(opts),
  message: (opts?: unknown) => window.ferrum.os.dialog.message(opts)
};
export const clipboard = {
  readText: () => window.ferrum.os.clipboard.readText(),
  writeText: (val: string) => window.ferrum.os.clipboard.writeText(val),
  clearText: () => window.ferrum.os.clipboard.clearText(),
  readImage: () => window.ferrum.os.clipboard.readImage(),
  writeImage: (img: unknown) => window.ferrum.os.clipboard.writeImage(img)
};
export const shell = {
  openUrl: (url: string) => window.ferrum.os.shell.openUrl(url),
  openPath: (path: string) => window.ferrum.os.shell.openPath(path),
  showInFolder: (path: string) => window.ferrum.os.shell.showInFolder(path)
};
