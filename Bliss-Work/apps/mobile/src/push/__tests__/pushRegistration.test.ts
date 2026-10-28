import {
  DEVICE_ID_KEY,
  getOrCreateDeviceId,
  maskToken,
  syncPushRegistration,
  unregisterPush,
  type PushDeps,
  type PushStorage,
} from '../pushRegistration';

const TOKEN = 'fcm-token-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAsecretTAIL';

function memoryStorage(initial: Record<string, string> = {}): PushStorage & { data: Record<string, string> } {
  const data = { ...initial };
  return { data, get: async (k) => data[k] ?? null, set: async (k, v) => void (data[k] = v) };
}

function makeDeps(over: Partial<PushDeps> = {}) {
  const logs: string[] = [];
  const register = jest.fn(async (_i: { deviceId: string; token: string; appVersion?: string }) => undefined);
  const deps: PushDeps = {
    getPermissions: async () => ({ granted: true, canAskAgain: true }),
    requestPermissions: jest.fn(async () => ({ granted: true })),
    getDeviceToken: async () => TOKEN,
    storage: memoryStorage(),
    register,
    appVersion: '0.1.0',
    log: (m, extra) => logs.push(m + ' ' + JSON.stringify(extra ?? {})),
    ...over,
  };
  return { deps, register, logs };
}

describe('syncPushRegistration', () => {
  it('permission granted -> registers the real FCM token with a stable device id', async () => {
    const { deps, register } = makeDeps();
    const r = await syncPushRegistration(deps);
    expect(r.status).toBe('registered');
    expect(register).toHaveBeenCalledTimes(1);
    const sent = register.mock.calls[0]![0];
    expect(sent.token).toBe(TOKEN);
    expect(sent.appVersion).toBe('0.1.0');
    expect(sent.deviceId.length).toBeGreaterThanOrEqual(8);
  });

  it('uses the SAME device id on every launch, so a rotated token replaces this install\'s row', async () => {
    const storage = memoryStorage();
    const a = makeDeps({ storage });
    const b = makeDeps({ storage, getDeviceToken: async () => 'a-different-rotated-token-0123456789' });
    await syncPushRegistration(a.deps);
    await syncPushRegistration(b.deps);
    expect(b.register.mock.calls[0]![0].deviceId).toBe(a.register.mock.calls[0]![0].deviceId);
    expect(b.register.mock.calls[0]![0].token).toBe('a-different-rotated-token-0123456789');
  });

  it('a token handed in by the refresh listener is registered as-is, without asking FCM again', async () => {
    const getDeviceToken = jest.fn(async () => TOKEN);
    const { deps, register } = makeDeps({ getDeviceToken });
    await syncPushRegistration(deps, { token: 'refreshed-token-xxxxxxxxxxxxxxxxxxxx' });
    expect(getDeviceToken).not.toHaveBeenCalled();
    expect(register.mock.calls[0]![0].token).toBe('refreshed-token-xxxxxxxxxxxxxxxxxxxx');
  });

  describe('notification permission (Android 13+)', () => {
    it('undetermined: asks exactly once, and registers if the user allows', async () => {
      const requestPermissions = jest.fn(async () => ({ granted: true }));
      const { deps, register } = makeDeps({ getPermissions: async () => ({ granted: false, canAskAgain: true }), requestPermissions });
      expect((await syncPushRegistration(deps)).status).toBe('registered');
      expect(requestPermissions).toHaveBeenCalledTimes(1);
      expect(register).toHaveBeenCalledTimes(1);
    });

    it('denied: reports denied, registers nothing, does not throw', async () => {
      const { deps, register } = makeDeps({
        getPermissions: async () => ({ granted: false, canAskAgain: true }),
        requestPermissions: async () => ({ granted: false }),
      });
      expect(await syncPushRegistration(deps)).toEqual({ status: 'denied', canAskAgain: false });
      expect(register).not.toHaveBeenCalled();
    });

    it('does not nag: after one prompt it never opens the system dialog again', async () => {
      const storage = memoryStorage();
      const requestPermissions = jest.fn(async () => ({ granted: false }));
      const mk = () => makeDeps({ storage, getPermissions: async () => ({ granted: false, canAskAgain: true }), requestPermissions });
      await syncPushRegistration(mk().deps);
      await syncPushRegistration(mk().deps);
      await syncPushRegistration(mk().deps);
      expect(requestPermissions).toHaveBeenCalledTimes(1);
    });

    it('permanently denied (cannot ask again): never prompts', async () => {
      const requestPermissions = jest.fn(async () => ({ granted: false }));
      const { deps } = makeDeps({ getPermissions: async () => ({ granted: false, canAskAgain: false }), requestPermissions });
      expect(await syncPushRegistration(deps)).toEqual({ status: 'denied', canAskAgain: false });
      expect(requestPermissions).not.toHaveBeenCalled();
    });

    it('granted later in system settings: the next sync registers', async () => {
      const storage = memoryStorage();
      const first = makeDeps({ storage, getPermissions: async () => ({ granted: false, canAskAgain: false }) });
      expect((await syncPushRegistration(first.deps)).status).toBe('denied');
      const second = makeDeps({ storage });
      expect((await syncPushRegistration(second.deps)).status).toBe('registered');
    });
  });

  describe('failures never throw and are reported', () => {
    it('no Firebase config in the build -> no-token, nothing sent to the backend', async () => {
      const { deps, register } = makeDeps({
        getDeviceToken: async () => {
          throw new Error('Default FirebaseApp is not initialized in this process');
        },
      });
      const r = await syncPushRegistration(deps);
      expect(r.status).toBe('no-token');
      expect((r as { reason: string }).reason).toMatch(/FirebaseApp/);
      expect(register).not.toHaveBeenCalled();
    });

    it('backend rejects the registration -> failed (the hook retries)', async () => {
      const { deps } = makeDeps({
        register: async () => {
          throw new Error('503 service unavailable');
        },
      });
      expect(await syncPushRegistration(deps)).toEqual({ status: 'failed', error: '503 service unavailable' });
    });

    it('permission lookup blowing up is contained', async () => {
      const { deps } = makeDeps({
        getPermissions: async () => {
          throw new Error('native module missing');
        },
      });
      expect((await syncPushRegistration(deps)).status).toBe('failed');
    });
  });

  it('never writes the full token (or any bearer secret) to the log', async () => {
    const { deps, logs } = makeDeps();
    await syncPushRegistration(deps);
    const all = logs.join('\n');
    expect(all).not.toContain(TOKEN);
    expect(all).not.toContain('secretTAIL' + 'X');
    expect(all).toContain(maskToken(TOKEN));
    expect(maskToken(TOKEN)).toMatch(/^…[\w-]{6} \(\d+ chars\)$/);
  });
});

describe('getOrCreateDeviceId', () => {
  it('creates once and then returns the stored value', async () => {
    const storage = memoryStorage();
    const first = await getOrCreateDeviceId(storage);
    expect(await getOrCreateDeviceId(storage)).toBe(first);
    expect(storage.data[DEVICE_ID_KEY]).toBe(first);
  });

  it('replaces a corrupt (too short) stored id', async () => {
    const storage = memoryStorage({ [DEVICE_ID_KEY]: 'x' });
    expect((await getOrCreateDeviceId(storage)).length).toBeGreaterThanOrEqual(8);
  });
});

describe('unregisterPush (sign-out)', () => {
  it('asks the backend to drop this install, by device id', async () => {
    const unregister = jest.fn(async (_i: { deviceId: string }) => undefined);
    await unregisterPush({ storage: memoryStorage({ [DEVICE_ID_KEY]: 'bw-device-1234' }), unregister, log: () => undefined });
    expect(unregister).toHaveBeenCalledWith({ deviceId: 'bw-device-1234' });
  });

  it('nothing to do when this install never registered', async () => {
    const unregister = jest.fn(async () => undefined);
    await unregisterPush({ storage: memoryStorage(), unregister, log: () => undefined });
    expect(unregister).not.toHaveBeenCalled();
  });

  it('a backend/network failure never blocks sign-out (does not throw)', async () => {
    const unregister = jest.fn(async () => {
      throw new Error('offline');
    });
    await expect(
      unregisterPush({ storage: memoryStorage({ [DEVICE_ID_KEY]: 'bw-device-1234' }), unregister, log: () => undefined }),
    ).resolves.toBeUndefined();
  });
});

describe('serverPush: a stored token is not a delivering push', () => {
  const reg = (answer: { pushEnabled?: boolean } | undefined) => makeDeps({ register: jest.fn(async () => answer) }).deps;

  it('the server says it can send -> serverPush true (the app may stand down in the background)', async () => {
    expect(await syncPushRegistration(reg({ pushEnabled: true }))).toMatchObject({ status: 'registered', serverPush: true });
  });
  it('the server says it cannot send (no FCM key) -> serverPush false (the app keeps its own notifications)', async () => {
    expect(await syncPushRegistration(reg({ pushEnabled: false }))).toMatchObject({ status: 'registered', serverPush: false });
  });
  it('an older server that does not say (204) -> serverPush false: never trust a push we cannot confirm', async () => {
    expect(await syncPushRegistration(reg(undefined))).toMatchObject({ status: 'registered', serverPush: false });
  });
});
