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

export interface AppMetadata {
  name: string;
  version: string;
  identifier: string;
}

export function onDeepLink(cb: (event: DeepLinkEvent) => void): () => void {
  return window.ferrum.app.onDeepLink(cb as (e: unknown) => void);
}
export function onSecondInstance(cb: (event: SecondInstanceEvent) => void): () => void {
  return window.ferrum.app.onSecondInstance(cb as (e: unknown) => void);
}
export function getLaunchArgs(): string[] { return window.ferrum.app.getLaunchArgs(); }

export function getMetadata(): Promise<AppMetadata> {
  return window.ferrum.app.getMetadata() as Promise<AppMetadata>;
}

export async function getName(): Promise<string> { return (await getMetadata()).name; }
export async function getVersion(): Promise<string> { return (await getMetadata()).version; }
export async function getIdentifier(): Promise<string> { return (await getMetadata()).identifier; }

/** Gracefully stop the Main process and all framework-managed children. */
export function quit(): Promise<void> {
  return window.ferrum.app.quit() as Promise<void>;
}
