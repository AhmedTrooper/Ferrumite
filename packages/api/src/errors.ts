/** Stable framework-level invoke rejection codes. */
export const FerrumInvokeErrorCode = {
  IpcOriginDenied: 'IPC_ORIGIN_DENIED',
  WindowIdentityMismatch: 'WINDOW_IDENTITY_MISMATCH',
  InvokeQueueFull: 'INVOKE_QUEUE_FULL',
  InvokeSerializationFailed: 'INVOKE_SERIALIZATION_FAILED',
  MainProcessUnavailable: 'MAIN_PROCESS_UNAVAILABLE',
} as const;

export type FerrumInvokeErrorCode =
  (typeof FerrumInvokeErrorCode)[keyof typeof FerrumInvokeErrorCode];

export interface FerrumInvokeError {
  readonly code: FerrumInvokeErrorCode;
  readonly message: string;
}

/** Narrow an unknown caught value to a framework invoke error. */
export function isFerrumInvokeError(value: unknown): value is FerrumInvokeError {
  if (typeof value !== 'object' || value === null) return false;
  const candidate = value as { code?: unknown; message?: unknown };
  return (
    typeof candidate.code === 'string' &&
    Object.values(FerrumInvokeErrorCode).includes(
      candidate.code as FerrumInvokeErrorCode,
    ) &&
    typeof candidate.message === 'string'
  );
}
