import AsyncStorage from '@react-native-async-storage/async-storage';

/**
 * Per-device "Mute notifications" for chats and channels — ONE store, read by the
 * screens (header menu, Channel Info) AND by the notification code, so the toggle
 * the user sees is the same state that decides whether a message raises an alert.
 *
 * There is no server-side mute API (muting is a personal preference, not
 * conversation state anyone else needs; web keeps its own in localStorage — see
 * packages/app/src/lib/conversationPrefs.ts), so this persists to AsyncStorage and
 * is therefore per device. Hydration is async: `whenMutedReady` lets a caller that
 * must not guess (the notification path) wait for it.
 */
const STORAGE_KEY = 'muted_conversations_v1';

/** Ids toggled OFF before hydration finished (so hydrating does not resurrect them). */
const pendingRemovals = new Set<string>();
let muted = new Set<string>();
let snapshot: readonly string[] = [];
const listeners = new Set<() => void>();

const hydrated: Promise<void> = AsyncStorage.getItem(STORAGE_KEY)
  .then((raw) => {
    const parsed: unknown = raw ? JSON.parse(raw) : [];
    const ids = Array.isArray(parsed) ? parsed.filter((x): x is string => typeof x === 'string') : [];
    // A toggle made before hydration finished must win over the stored list.
    for (const id of ids) if (!pendingRemovals.has(id)) muted.add(id);
    publish();
  })
  .catch(() => undefined);

function publish(): void {
  snapshot = [...muted];
  listeners.forEach((l) => l());
}

export function whenMutedReady(): Promise<void> {
  return hydrated;
}

export function isConversationMuted(id: string): boolean {
  return muted.has(id);
}

/** Flip one conversation/channel; returns the new muted state. */
export function toggleConversationMuted(id: string): boolean {
  const nowMuted = !muted.has(id);
  if (nowMuted) {
    muted.add(id);
    pendingRemovals.delete(id);
  } else {
    muted.delete(id);
    pendingRemovals.add(id);
  }
  publish();
  AsyncStorage.setItem(STORAGE_KEY, JSON.stringify([...muted])).catch(() => undefined);
  return nowMuted;
}

export function subscribeMuted(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** Stable between changes — what useSyncExternalStore needs. */
export function mutedSnapshot(): readonly string[] {
  return snapshot;
}

/** Test seam: forget everything (the module is a singleton). */
export function __resetMutedForTests(): void {
  muted = new Set();
  snapshot = [];
  pendingRemovals.clear();
}
