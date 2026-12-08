import { createContext, useContext } from 'react';
import type { ApplyResult, UpdateState } from './updateManager';

export interface UpdateContextValue {
  state: UpdateState;
  /** Download the update if one is waiting. Throttled; safe to call from a button. */
  check: () => Promise<void>;
  /** Restart into the downloaded update, unless a call/meeting/upload is in progress. */
  apply: () => Promise<ApplyResult>;
  dismissBusyNotice: () => void;
}

const INERT_STATE: UpdateState = { status: 'unsupported', rollback: false, lastCheckedAt: null, lastError: null, failures: 0, blockedByBusy: false };
const INERT: UpdateContextValue = {
  state: INERT_STATE,
  check: () => Promise.resolve(),
  apply: () => Promise.resolve('unsupported'),
  dismissBusyNotice: () => {},
};
export const Ctx = createContext<UpdateContextValue>(INERT);

export function useUpdates(): UpdateContextValue {
  return useContext(Ctx);
}

/** Test/host helper: supply a fixed value. */
export const UpdatesContext = Ctx;
