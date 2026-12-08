import { createUpdatesAdapter, defaultLoaders, type NativeLoaders } from '../updatesAdapter';

const loaders = (over: Partial<NativeLoaders> = {}): NativeLoaders => ({ updates: () => null, application: () => null, isDev: false, ...over });

describe('createUpdatesAdapter', () => {
  it('reports "cannot update" and never throws when the native modules are absent', async () => {
    const a = createUpdatesAdapter(loaders());
    expect(a.canUpdate).toBe(false);
    expect(a.runtimeVersion()).toBeNull();
    expect(a.nativeAppVersion()).toBeNull();
    expect(await a.check()).toEqual({ actionable: false, isRollBackToEmbedded: false });
    expect(await a.fetch()).toEqual({ downloaded: false, isRollBackToEmbedded: false });
    await expect(a.reload()).resolves.toBeUndefined();
  });

  it('the default loaders tolerate a missing module (expo-updates is not installed in every checkout)', () => {
    expect(() => createUpdatesAdapter(defaultLoaders)).not.toThrow();
  });

  it('is disabled in a development build even when the module is present and enabled', () => {
    const mod = { isEnabled: true, checkForUpdateAsync: jest.fn(), fetchUpdateAsync: jest.fn(), reloadAsync: jest.fn() };
    const a = createUpdatesAdapter(loaders({ updates: () => mod, isDev: true }));
    expect(a.canUpdate).toBe(false);
    expect(mod.checkForUpdateAsync).not.toHaveBeenCalled();
  });

  it('is disabled when expo-updates reports itself disabled', () => {
    const mod = { isEnabled: false, checkForUpdateAsync: jest.fn(), fetchUpdateAsync: jest.fn(), reloadAsync: jest.fn() };
    expect(createUpdatesAdapter(loaders({ updates: () => mod })).canUpdate).toBe(false);
  });

  it('maps the expo-updates results, including rollback directives', async () => {
    const mod = {
      isEnabled: true,
      runtimeVersion: ' 1 ',
      channel: 'production',
      updateId: 'abc',
      isEmbeddedLaunch: false,
      checkForUpdateAsync: jest.fn().mockResolvedValueOnce({ isAvailable: true }).mockResolvedValueOnce({ isAvailable: false, isRollBackToEmbedded: true }).mockResolvedValueOnce({ isAvailable: false }),
      fetchUpdateAsync: jest.fn().mockResolvedValueOnce({ isNew: true }).mockResolvedValueOnce({ isNew: false, isRollBackToEmbedded: true }),
      reloadAsync: jest.fn().mockResolvedValue(undefined),
    };
    const a = createUpdatesAdapter(loaders({ updates: () => mod, application: () => ({ nativeApplicationVersion: '0.1.0' }) }));
    expect(a.canUpdate).toBe(true);
    expect(a.runtimeVersion()).toBe('1');
    expect(a.nativeAppVersion()).toBe('0.1.0');
    expect(a.describe()).toEqual({ updateId: 'abc', channel: 'production', isEmbeddedLaunch: false });
    expect(await a.check()).toEqual({ actionable: true, isRollBackToEmbedded: false });
    expect(await a.check()).toEqual({ actionable: true, isRollBackToEmbedded: true });
    expect(await a.check()).toEqual({ actionable: false, isRollBackToEmbedded: false });
    expect(await a.fetch()).toEqual({ downloaded: true, isRollBackToEmbedded: false });
    expect(await a.fetch()).toEqual({ downloaded: true, isRollBackToEmbedded: true });
    await a.reload();
    expect(mod.reloadAsync).toHaveBeenCalledTimes(1);
  });

  it('ignores non-string/blank native values', () => {
    const a = createUpdatesAdapter(loaders({ updates: () => ({ isEnabled: true, runtimeVersion: 7 as unknown as string, checkForUpdateAsync: jest.fn(), fetchUpdateAsync: jest.fn(), reloadAsync: jest.fn() }), application: () => ({ nativeApplicationVersion: '  ' }) }));
    expect(a.runtimeVersion()).toBeNull();
    expect(a.nativeAppVersion()).toBeNull();
  });
});
