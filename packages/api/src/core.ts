export interface InvokeOptions {}
import type { WindowFerrum } from './window_ferrum';
declare global {
  interface Window {
    // P-06: was `any`. The structural `WindowFerrum` interface in
    // `./window_ferrum` enumerates every method the shim installs,
    // so the wrappers below are now type-checked against the real
    // surface instead of escaping through `any`. To regenerate the
    // interface after a shim change, run the generator in
    // `scripts/generate_window_ferrum_types.ts`.
    ferrum: WindowFerrum;
  }
}
export function invoke<T>(cmd: string, args?: unknown): Promise<T> {
  return window.ferrum.invoke(cmd, args) as Promise<T>;
}
export function listen<T>(event: string, callback: (data: T) => void): () => void {
  return window.ferrum.listen(event, callback as (data: unknown) => void);
}
export function listen_binary<T>(event: string, callback: (data: T) => void): () => void {
  return window.ferrum.listen_binary(event, callback as (data: unknown) => void);
}
export function emit(event: string, payload?: unknown): Promise<unknown> {
  return window.ferrum.emit(event, payload);
}
