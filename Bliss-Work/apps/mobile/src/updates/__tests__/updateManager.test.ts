import { ERROR_BACKOFF_BASE_MS, MIN_CHECK_GAP_MS, UpdateManager } from '../updateManager';
import type { UpdatesAdapter } from '../updatesAdapter';

function fakeAdapter(over: Partial<UpdatesAdapter> = {}): UpdatesAdapter & { calls: string[] } {
  const calls: string[] = [];
  return {
    calls,
    canUpdate: true,
    runtimeVersion: () => '1',
    nativeAppVersion: () => '0.1.0',
    describe: () => ({ updateId: null, channel: 'production', isEmbeddedLaunch: true }),
    check: async () => {
      calls.push('check');
      return { actionable: true, isRollBackToEmbedded: false };
    },
    fetch: async () => {
      calls.push('fetch');
      return { downloaded: true, isRollBackToEmbedded: false };
    },
    reload: async () => {
      calls.push('reload');
    },
    ...over,
  };
}

function setup(over: Partial<UpdatesAdapter> = {}, busy = false) {
  const adapter = fakeAdapter(over);
  let t = 1_000_000;
  let isBusy = busy;
  const m = new UpdateManager({ adapter, isBusy: () => isBusy, now: () => t });
  return { m, adapter, advance: (ms: number) => (t += ms), setBusy: (b: boolean) => (isBusy = b) };
}

describe('UpdateManager', () => {
  it('check -> download -> ready, and never reloads by itself', async () => {
    const { m, adapter } = setup();
    await m.check();
    expect(m.getState().status).toBe('ready');
    expect(adapter.calls).toEqual(['check', 'fetch']);
    expect(adapter.calls).not.toContain('reload');
  });

  it('stays idle and does not download when nothing is new', async () => {
    const { m, adapter } = setup({ check: async () => ({ actionable: false, isRollBackToEmbedded: false }) });
    await m.check();
    expect(m.getState().status).toBe('idle');
    expect(adapter.calls).toEqual([]);
    expect(m.getState().lastCheckedAt).not.toBeNull();
  });

  it('is single-flight', async () => {
    let release!: () => void;
    const gate = new Promise<void>((r) => (release = r));
    const { m, adapter } = setup({
      check: async () => {
        await gate;
        return { actionable: false, isRollBackToEmbedded: false };
      },
    });
    const a = m.check();
    const b = m.check();
    release();
    await Promise.all([a, b]);
    expect(adapter.calls.length).toBe(0);
    expect(m.getState().status).toBe('idle');
  });

  it('throttles checks, and force bypasses the throttle', async () => {
    let n = 0;
    const { m, advance } = setup({
      check: async () => {
        n++;
        return { actionable: false, isRollBackToEmbedded: false };
      },
    });
    await m.check();
    await m.check();
    expect(n).toBe(1);
    advance(MIN_CHECK_GAP_MS - 1);
    await m.check();
    expect(n).toBe(1);
    advance(2);
    await m.check();
    expect(n).toBe(2);
    await m.check({ force: true });
    expect(n).toBe(3);
  });

  it('does not download a second update while one is ready', async () => {
    const { m, adapter, advance } = setup();
    await m.check();
    advance(MIN_CHECK_GAP_MS * 2);
    await m.check({ force: true });
    expect(adapter.calls.filter((c) => c === 'fetch').length).toBe(1);
  });

  it('apply refuses while busy (call/meeting/upload) and reloads once idle', async () => {
    const { m, adapter, setBusy } = setup({}, true);
    await m.check();
    expect(await m.apply()).toBe('busy');
    expect(m.getState().blockedByBusy).toBe(true);
    expect(adapter.calls).not.toContain('reload');
    m.dismissBusyNotice();
    expect(m.getState().blockedByBusy).toBe(false);
    expect(m.getState().status).toBe('ready'); // still holding the update for the next cold start
    setBusy(false);
    expect(await m.apply()).toBe('reloading');
    expect(adapter.calls).toContain('reload');
  });

  it('apply with nothing downloaded does nothing', async () => {
    const { m, adapter } = setup();
    expect(await m.apply()).toBe('nothing_to_apply');
    expect(adapter.calls).toEqual([]);
  });

  it('keeps the running app on failure, records a short reason, and backs off', async () => {
    let fail = true;
    const { m, advance } = setup({
      check: async () => {
        if (fail) throw Object.assign(new Error('https://u.expo.dev/secret?token=abc'), { code: 'ERR_UPDATES_CHECK' });
        return { actionable: false, isRollBackToEmbedded: false };
      },
    });
    await m.check();
    const s = m.getState();
    expect(s.status).toBe('error');
    expect(s.lastError).toBe('ERR_UPDATES_CHECK');
    expect(JSON.stringify(s)).not.toContain('token');
    expect(s.failures).toBe(1);
    // inside the back-off window: not retried
    advance(ERROR_BACKOFF_BASE_MS - 1);
    fail = false;
    await m.check();
    expect(m.getState().status).toBe('error');
    advance(2);
    await m.check();
    expect(m.getState().status).toBe('idle');
    expect(m.getState().failures).toBe(0);
  });

  it('an unexpected error without a code is classified generically (no message leaked)', async () => {
    const { m } = setup({ fetch: async () => { throw new Error('disk path /data/user/0/secret'); } });
    await m.check();
    expect(m.getState().lastError).toBe('ERR_UPDATE');
  });

  it('a failed reload keeps the downloaded update available', async () => {
    const { m } = setup({ reload: async () => { throw new Error('boom'); } });
    await m.check();
    expect(await m.apply()).toBe('failed');
    expect(m.getState().status).toBe('ready');
    expect(m.getState().lastError).toBe('ERR_UPDATE');
  });

  it('surfaces a rollback-to-embedded directive', async () => {
    const { m } = setup({
      check: async () => ({ actionable: true, isRollBackToEmbedded: true }),
      fetch: async () => ({ downloaded: true, isRollBackToEmbedded: true }),
    });
    await m.check();
    expect(m.getState()).toMatchObject({ status: 'ready', rollback: true });
  });

  it('is a complete no-op when updates are unavailable (dev build / module absent)', async () => {
    const { m, adapter } = setup({ canUpdate: false });
    expect(m.getState().status).toBe('unsupported');
    await m.check({ force: true });
    expect(await m.apply()).toBe('unsupported');
    expect(adapter.calls).toEqual([]);
  });

  it('notifies subscribers and supports unsubscribe', async () => {
    const { m } = setup();
    const seen: string[] = [];
    const off = m.subscribe(() => seen.push(m.getState().status));
    await m.check();
    expect(seen).toEqual(['checking', 'downloading', 'ready']);
    off();
    await m.apply();
    expect(seen.length).toBe(3);
  });
});
