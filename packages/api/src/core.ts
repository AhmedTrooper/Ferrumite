export interface InvokeOptions {}
declare global {
  interface Window {
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    ferrum: any;
  }
}
export function invoke<T>(cmd: string, args?: unknown): Promise<T> {
  return window.ferrum.invoke(cmd, args);
}
export function listen<T>(event: string, callback: (data: T) => void): () => void {
  return window.ferrum.listen(event, callback);
}
export function listen_binary<T>(event: string, callback: (data: T) => void): () => void {
  return window.ferrum.listen_binary(event, callback);
}
export function emit(event: string, payload?: unknown): Promise<unknown> {
  return window.ferrum.emit(event, payload);
}
