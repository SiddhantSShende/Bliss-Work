jest.mock('@react-native-async-storage/async-storage', () => ({ __esModule: true, default: { getItem: jest.fn(), setItem: jest.fn(), removeItem: jest.fn() } }));
import { CACHE_KEY } from '@taskboard/app/lib/featureControl/cache';
import { HydratedKeyValueStore } from '../hydratedStore';

const fakeStorage = (initial: Record<string, string> = {}, opts: { failRead?: boolean; failWrite?: boolean } = {}) => {
  const data = new Map(Object.entries(initial));
  return {
    data,
    getItem: jest.fn(async (k: string) => {
      if (opts.failRead) throw new Error('read');
      return data.get(k) ?? null;
    }),
    setItem: jest.fn(async (k: string, v: string) => {
      if (opts.failWrite) throw new Error('write');
      data.set(k, v);
    }),
    removeItem: jest.fn(async (k: string) => void data.delete(k)),
  };
};

describe('HydratedKeyValueStore', () => {
  it('reads as empty until hydrated, then serves the persisted cache synchronously', async () => {
    const st = fakeStorage({ [CACHE_KEY]: '{"v":1}' });
    const s = new HydratedKeyValueStore(st);
    expect(s.getItem(CACHE_KEY)).toBeNull();
    await s.hydrate();
    expect(s.getItem(CACHE_KEY)).toBe('{"v":1}');
  });

  it('hydrates once', async () => {
    const st = fakeStorage({ [CACHE_KEY]: 'x' });
    const s = new HydratedKeyValueStore(st);
    await Promise.all([s.hydrate(), s.hydrate()]);
    expect(st.getItem).toHaveBeenCalledTimes(1);
  });

  it('writes through and removes through, but memory is authoritative', async () => {
    const st = fakeStorage();
    const s = new HydratedKeyValueStore(st);
    await s.hydrate();
    s.setItem(CACHE_KEY, 'a');
    expect(s.getItem(CACHE_KEY)).toBe('a');
    expect(st.setItem).toHaveBeenCalledWith(CACHE_KEY, 'a');
    s.removeItem(CACHE_KEY);
    expect(s.getItem(CACHE_KEY)).toBeNull();
    expect(st.removeItem).toHaveBeenCalledWith(CACHE_KEY);
  });

  it('a write made while hydrating wins over what was on disk', async () => {
    const st = fakeStorage({ [CACHE_KEY]: 'old' });
    const s = new HydratedKeyValueStore(st);
    const h = s.hydrate();
    s.setItem(CACHE_KEY, 'new');
    await h;
    expect(s.getItem(CACHE_KEY)).toBe('new');
  });

  it('unreadable storage means "no cache", never a throw', async () => {
    const s = new HydratedKeyValueStore(fakeStorage({ [CACHE_KEY]: 'x' }, { failRead: true }));
    await expect(s.hydrate()).resolves.toBeUndefined();
    expect(s.getItem(CACHE_KEY)).toBeNull();
  });

  it('a failing write is swallowed and the in-memory value still serves this session', async () => {
    const s = new HydratedKeyValueStore(fakeStorage({}, { failWrite: true }));
    await s.hydrate();
    expect(() => s.setItem(CACHE_KEY, 'v')).not.toThrow();
    await Promise.resolve();
    expect(s.getItem(CACHE_KEY)).toBe('v');
  });
});
