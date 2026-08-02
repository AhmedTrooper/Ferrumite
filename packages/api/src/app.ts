export type DeepLinkOrigin = 'cold-start' | 'secondary-instance';

export interface DeepLinkEvent {
  urls: string[];
  origin: DeepLinkOrigin;
  argv: string[];
}

export interface SecondInstanceEvent {
  from_pid: number;
  argv: string[];
  launched_at_ms: number;
}

export function onDeepLink(cb: (event: DeepLinkEvent) => void): () => void {
  return window.ferrum.app.onDeepLink(cb as (e: unknown) => void);
}
export function onSecondInstance(cb: (event: SecondInstanceEvent) => void): () => void {
  return window.ferrum.app.onSecondInstance(cb as (e: unknown) => void);
}
export function getLaunchArgs(): string[] { return window.ferrum.app.getLaunchArgs(); }

/** Gracefully stop the Main process and all framework-managed children. */
export function quit(): Promise<void> {
  return window.ferrum.app.quit() as Promise<void>;
}
