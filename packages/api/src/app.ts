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

export type AppExitReason = 'quit' | 'relaunch';
export interface BeforeExitEvent { reason: AppExitReason; }

export type AppPathName = 'appData' | 'temp' | 'executable';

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
export async function getPath(name: AppPathName): Promise<string> {
  const result = await window.ferrum.app.getPath(name) as { path: string };
  return result.path;
}

/** Gracefully stop the Main process and all framework-managed children. */
export function quit(): Promise<void> {
  return window.ferrum.app.quit() as Promise<void>;
}

/** Relaunch the current executable after graceful framework teardown. */
export function relaunch(args?: string[]): Promise<void> {
  return window.ferrum.app.relaunch(args) as Promise<void>;
}

export function onBeforeExit(cb: (event: BeforeExitEvent) => void): () => void {
  return window.ferrum.app.onBeforeExit(cb as (event: unknown) => void);
}
