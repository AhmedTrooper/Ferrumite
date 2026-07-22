export interface InvokeOptions {}
declare global {
  interface Window {
    ferrum: any;
  }
}
export function invoke<T>(cmd: string, args?: any): Promise<T> {
  return window.ferrum.invoke(cmd, args);
}
export function listen<T>(event: string, callback: (data: T) => void): () => void {
  return window.ferrum.listen(event, callback);
}
export function listen_binary<T>(event: string, callback: (data: T) => void): () => void {
  return window.ferrum.listen_binary(event, callback);
}
export function emit(event: string, payload?: any): Promise<any> {
  return window.ferrum.emit(event, payload);
}
