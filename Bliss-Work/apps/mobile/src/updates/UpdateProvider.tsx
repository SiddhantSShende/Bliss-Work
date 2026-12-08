import { useEffect, useMemo, useSyncExternalStore, type ReactNode } from 'react';
import { AppState } from 'react-native';
import { logger } from '@taskboard/shared';
import { useCalls } from '../calls/CallProvider';
import { isAppBusy } from './busyRegistry';
import { UpdateManager } from './updateManager';
import { Ctx, type UpdateContextValue } from './updatesContext';
import { createUpdatesAdapter, type UpdatesAdapter } from './updatesAdapter';

/**
 * Owns the single UpdateManager. Checks once the app is up and each time it returns to the foreground (the manager
 * throttles), never while a call/meeting/upload is active, and never reloads by itself. Must sit INSIDE CallProvider
 * (it reads the live call state for the busy guard).
 */
export function UpdateProvider({ children, adapter, isBusyOverride }: { children: ReactNode; adapter?: UpdatesAdapter; isBusyOverride?: () => boolean }) {
  const { direct, room } = useCalls();
  const isBusy = useMemo(() => isBusyOverride ?? (() => isAppBusy() || direct.getSnapshot().phase !== 'idle' || room.busy), [isBusyOverride, direct, room]);
  const manager = useMemo(
    () =>
      new UpdateManager({
        adapter: adapter ?? createUpdatesAdapter(),
        isBusy,
        log: (event, data) => logger.warn(`updates:${event}`, data),
      }),
    [adapter, isBusy],
  );
  const state = useSyncExternalStore(manager.subscribe, manager.getState);

  useEffect(() => {
    const quietCheck = () => {
      if (!isBusy()) void manager.check();
    };
    quietCheck();
    const sub = AppState.addEventListener('change', (s) => {
      if (s === 'active') quietCheck();
    });
    return () => sub.remove();
  }, [manager, isBusy]);

  const value = useMemo<UpdateContextValue>(
    () => ({ state, check: () => manager.check({ force: true }), apply: () => manager.apply(), dismissBusyNotice: () => manager.dismissBusyNotice() }),
    [manager, state],
  );
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

export { useUpdates, UpdatesContext, type UpdateContextValue } from './updatesContext';
