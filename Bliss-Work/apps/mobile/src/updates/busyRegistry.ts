import { useEffect } from 'react';

/**
 * "Is it unsafe to restart the app right now?" — a tiny registry any screen can report into.
 *
 * Sources register while their work is in flight (an active call or meeting, a chat attachment upload / send). The
 * UpdateManager asks `isAppBusy()` before it reloads. A source that never registers simply is not protected: the restart
 * is always user-initiated ("Restart now"), so this is a guard rail, not the only safeguard.
 */
const sources = new Map<symbol, string>();

export function registerBusySource(name: string): () => void {
  const key = Symbol(name);
  sources.set(key, name);
  return () => void sources.delete(key);
}

export function isAppBusy(): boolean {
  return sources.size > 0;
}

/** Names of what is busy, for tests and diagnostics (never shown to the user). */
export function busySources(): string[] {
  return [...sources.values()];
}

/** Report `name` as busy for as long as `active` is true and the component is mounted. */
export function useBusyWhile(name: string, active: boolean): void {
  useEffect(() => {
    if (!active) return undefined;
    return registerBusySource(name);
  }, [name, active]);
}
