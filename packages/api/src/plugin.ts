export function invoke(pluginId: string, cmd: string, args?: unknown): Promise<unknown> { return window.ferrum.plugin.invoke(pluginId, cmd, args); }
export function list(): Promise<unknown> { return window.ferrum.plugin.list(); }
export function kill(pluginId: string): Promise<unknown> { return window.ferrum.plugin.kill(pluginId); }
export function importFile(pluginId: string, destination: string): Promise<unknown> {
  return window.ferrum.plugin.importFile(pluginId, destination);
}
