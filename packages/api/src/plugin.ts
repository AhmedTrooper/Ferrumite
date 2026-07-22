export function invoke(pluginId: string, cmd: string, args?: any): Promise<any> { return window.ferrum.plugin.invoke(pluginId, cmd, args); }
export function list(): Promise<any> { return window.ferrum.plugin.list(); }
