export interface ProcessHandle { id: string; pid: number; }
export interface ProcessListResult { ok: ProcessSummary[]; }
export interface ProcessSummary {
  id: string;
  pid: number;
  program: string;
  args: string[];
  label: string | null;
  status: string;
  started_at_ms: number;
}
export interface KillTreeResult { ok: { killed: number }; }
export interface OperationResult { ok: true; }

export function spawn(spec?: unknown): Promise<{ ok: ProcessHandle }> {
  return window.ferrum.process.spawn(spec) as Promise<{ ok: ProcessHandle }>;
}
export function list(): Promise<ProcessListResult> {
  return window.ferrum.process.list() as Promise<ProcessListResult>;
}
export function get(id: string): Promise<unknown> { return window.ferrum.process.get(id); }
export function kill(id: string, signal?: string): Promise<OperationResult> {
  return window.ferrum.process.kill(id, signal) as Promise<OperationResult>;
}
export function killTree(id: string, graceMs?: number): Promise<KillTreeResult> {
  return window.ferrum.process.killTree(id, graceMs) as Promise<KillTreeResult>;
}
export interface ShutdownAllResult {
  ok: true;
}

export function shutdownAll(graceMs?: number): Promise<ShutdownAllResult> {
  return window.ferrum.process.shutdownAll(graceMs) as Promise<ShutdownAllResult>;
}
export function onEvent(name: string, cb: (e: unknown) => void): () => void { return window.ferrum.process.onEvent(name, cb); }
export function onSpawned(cb: (e: unknown) => void): () => void { return window.ferrum.process.onSpawned(cb); }
export function onExited(cb: (e: unknown) => void): () => void { return window.ferrum.process.onExited(cb); }
export function onKilled(cb: (e: unknown) => void): () => void { return window.ferrum.process.onKilled(cb); }
export function onFailed(cb: (e: unknown) => void): () => void { return window.ferrum.process.onFailed(cb); }
export function onStdout(cb: (e: unknown) => void): () => void { return window.ferrum.process.onStdout(cb); }
export function onStderr(cb: (e: unknown) => void): () => void { return window.ferrum.process.onStderr(cb); }
export type HelperLifecycleEvent = {
  kind: 'helper-started' | 'helper-crashed' | 'watchdog-timeout';
  id: string;
  pid: number;
  data?: { role: 'app-helper' };
};
export type HelperRecoveredEvent = {
  kind: 'helper-recovered';
  id: string;
  pid: number;
  data: {
    role: 'app-helper';
    attempt: number;
    previous_pid: number;
    new_pid: number;
    restored_windows: string[];
    configured_windows: string[];
    runtime_windows: string[];
  };
};
export type HelperRecoveryExhaustedEvent = {
  kind: 'helper-recovery-exhausted';
  id: string;
  pid: number;
  data: { role: 'app-helper'; attempts: number; max_attempts: number };
};
export function onHelperStarted(cb: (e: HelperLifecycleEvent) => void): () => void { return window.ferrum.process.onEvent('helper-started', cb as (e: unknown) => void); }
export function onHelperCrashed(cb: (e: HelperLifecycleEvent) => void): () => void { return window.ferrum.process.onEvent('helper-crashed', cb as (e: unknown) => void); }
export function onHelperRecovered(cb: (e: HelperRecoveredEvent) => void): () => void { return window.ferrum.process.onEvent('helper-recovered', cb as (e: unknown) => void); }
export function onHelperRecoveryExhausted(cb: (e: HelperRecoveryExhaustedEvent) => void): () => void { return window.ferrum.process.onEvent('helper-recovery-exhausted', cb as (e: unknown) => void); }
export function onWatchdogTimeout(cb: (e: HelperLifecycleEvent) => void): () => void { return window.ferrum.process.onEvent('watchdog-timeout', cb as (e: unknown) => void); }
export function onStdoutChunk(cb: (e: unknown) => void): () => void { return window.ferrum.process.onStdoutChunk(cb); }
export function onStderrChunk(cb: (e: unknown) => void): () => void { return window.ferrum.process.onStderrChunk(cb); }
export function getTrimmed(bytes: Uint8Array | string): string { return window.ferrum.process.getTrimmed(bytes); }
