/**
 * A fresh random UUID (v4) for a forward batch. The server only needs it to be unique and well formed — it is an
 * idempotency token, not a secret — so `crypto.randomUUID` is used where the runtime has it (Hermes with the
 * app's random-values polyfill) and a Math.random-based v4 otherwise.
 */
export function newBatchId(): string {
  const c = (globalThis as { crypto?: { randomUUID?: () => string } }).crypto;
  if (typeof c?.randomUUID === 'function') return c.randomUUID();
  return 'xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx'.replace(/[xy]/g, (ch) => {
    const r = Math.floor(Math.random() * 16);
    return (ch === 'x' ? r : (r & 0x3) | 0x8).toString(16);
  });
}
