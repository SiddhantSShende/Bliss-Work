import AsyncStorage from '@react-native-async-storage/async-storage';
import type { KeyValueStore } from '@taskboard/app/lib/featureControl/cache';
import { CACHE_KEY } from '@taskboard/app/lib/featureControl/cache';

/**
 * The shared ConfigCache is SYNCHRONOUS (it was written for localStorage); AsyncStorage is async. This adapter bridges
 * them: `hydrate()` reads the one cache key into memory once, then reads are served from memory and writes go through to
 * AsyncStorage in the background (failures swallowed — the in-memory value still drives this session).
 *
 * Holds NO secrets: only the validated remote configuration (booleans, version numbers, short plain text), exactly as on
 * desktop. Tokens stay in the Keychain (services/secureStore.ts) and never pass through here.
 *
 * Until `hydrate()` resolves the store reads as empty; the provider does not start the controller before that, so a
 * not-yet-loaded cache can never be mistaken for "no cache".
 */
export class HydratedKeyValueStore implements KeyValueStore {
  private mem = new Map<string, string>();
  private hydration: Promise<void> | null = null;

  constructor(private readonly storage: Pick<typeof AsyncStorage, 'getItem' | 'setItem' | 'removeItem'> = AsyncStorage) {}

  hydrate(): Promise<void> {
    this.hydration ??= (async () => {
      try {
        const v = await this.storage.getItem(CACHE_KEY);
        // A write that happened while loading wins over what was on disk.
        if (typeof v === 'string' && !this.mem.has(CACHE_KEY)) this.mem.set(CACHE_KEY, v);
      } catch {
        /* unreadable storage == no cache */
      }
    })();
    return this.hydration;
  }

  getItem(key: string): string | null {
    return this.mem.get(key) ?? null;
  }

  setItem(key: string, value: string): void {
    this.mem.set(key, value);
    void Promise.resolve(this.storage.setItem(key, value)).catch(() => undefined);
  }

  removeItem(key: string): void {
    this.mem.delete(key);
    void Promise.resolve(this.storage.removeItem(key)).catch(() => undefined);
  }
}
