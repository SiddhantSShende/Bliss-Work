import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { act, create } from 'react-test-renderer';
import { useSession } from '@taskboard/app/store/session';
import { CACHE_KEY } from '@taskboard/app/lib/featureControl/cache';
import { DEFAULT_FEATURES } from '@taskboard/app/lib/featureControl/effective';
import type { UpdatesAdapter } from '../../updates/updatesAdapter';
import { HydratedKeyValueStore } from '../hydratedStore';
import { currentPlatform } from '../context';
import { MobileFeatureControlProvider, useMobileFeatureControl, type MobileFeatureControlValue } from '../MobileFeatureControlProvider';

jest.mock('@react-native-async-storage/async-storage', () => ({ __esModule: true, default: { getItem: jest.fn(), setItem: jest.fn(), removeItem: jest.fn() } }));
const mockApi = { clientConfig: jest.fn() };
jest.mock('@taskboard/app/lib/runtime', () => ({ useRuntime: () => ({ api: mockApi }) }));

const golden = (name: string) => {
  const f = JSON.parse(readFileSync(resolve(__dirname, `../../../../../contracts/mobile-ota/client-config.${name}.v1.golden.json`), 'utf8'));
  return { ...f.expected.body, etag: f.expected.etag };
};
const adapter = (over: Partial<UpdatesAdapter> = {}): UpdatesAdapter => ({
  canUpdate: true,
  runtimeVersion: () => '1',
  nativeAppVersion: () => '1.2.0',
  describe: () => ({ updateId: null, channel: null, isEmbeddedLaunch: true }),
  check: async () => ({ actionable: false, isRollBackToEmbedded: false }),
  fetch: async () => ({ downloaded: false, isRollBackToEmbedded: false }),
  reload: async () => {},
  ...over,
});
const memStorage = (initial: Record<string, string> = {}) => {
  const data = new Map(Object.entries(initial));
  return { data, getItem: async (k: string) => data.get(k) ?? null, setItem: async (k: string, v: string) => void data.set(k, v), removeItem: async (k: string) => void data.delete(k) };
};
const user = (id: string, orgId: string) => ({ id, orgId, displayName: 'x', username: 'x', roles: [] }) as never;
const signIn = (id: string, orgId: string) => act(async () => useSession.setState({ status: 'authed', user: user(id, orgId), accessToken: 't', expiresAt: Date.now() + 1e6 } as never));
const signOutNow = () => act(async () => useSession.setState({ status: 'anon', user: null, accessToken: null, expiresAt: null } as never));
const flush = async () => {
  for (let i = 0; i < 6; i++) await act(async () => void (await Promise.resolve()));
};

let latest: MobileFeatureControlValue;
function Probe() {
  latest = useMobileFeatureControl();
  return null;
}
// Catalogue fallback (`resolveFeatures(null)`): everything at its fallback EXCEPT deferred `feature.mail.external`
// (`fallback: false`, docs/architecture/DEFERRED_EXTERNAL_MAIL_V2.md). Never assume every feature defaults to true.
function expectCatalogueDefaults() {
  expect(latest.features).toEqual(DEFAULT_FEATURES);
  expect(latest.features['module.mail']).toBe(true);
  expect(latest.features['feature.mail.external']).toBe(false);
}
const mounted: ReturnType<typeof create>[] = [];
async function mount(store: HydratedKeyValueStore, ad = adapter()) {
  let r!: ReturnType<typeof create>;
  await act(async () => {
    r = create(
      <MobileFeatureControlProvider adapter={ad} store={store}>
        <Probe />
      </MobileFeatureControlProvider>,
    );
  });
  mounted.push(r);
  await flush();
  return r;
}

beforeEach(() => {
  jest.useFakeTimers();
  mockApi.clientConfig.mockReset();
  useSession.setState({ status: 'anon', user: null, accessToken: null, expiresAt: null } as never);
});
afterEach(() => {
  // Providers react to the process-wide session store: unmount every tree so one test cannot leak calls into the next.
  for (const r of mounted.splice(0)) act(() => r.unmount());
  jest.useRealTimers();
});

describe('MobileFeatureControlProvider', () => {
  it('before sign-in: nothing is fetched and catalogue fallback defaults apply', async () => {
    await mount(new HydratedKeyValueStore(memStorage()));
    expect(mockApi.clientConfig).not.toHaveBeenCalled();
    expectCatalogueDefaults();
    expect(latest.version.state).toBe('ok'); // a version but no policy
  });

  it('requests with platform, NATIVE version and RUNTIME version (never an update id), then applies the answer', async () => {
    mockApi.clientConfig.mockResolvedValue({ status: 'ok', body: golden('ios') });
    await mount(new HydratedKeyValueStore(memStorage()));
    await signIn('u1', 'o1');
    await flush();
    expect(mockApi.clientConfig).toHaveBeenCalledWith({ platform: 'ios', version: '1.2.0', runtime: '1', schema: 1, etag: null });
    expect(latest.features['module.meetings']).toBe(false); // kill switch
    expect(latest.features['module.mail']).toBe(false);
    expect(latest.features['module.chats']).toBe(true);
    expect(latest.version.state).toBe('update_available'); // 1.2.0 < recommended 1.4.0, >= minimum 1.1.0
    expect(latest.appVersion).toBe('1.2.0');
    expect(latest.runtimeVersion).toBe('1');
    expect(latest.state.source).toBe('network');
  });

  it('persists the validated config and a restart uses it while offline', async () => {
    mockApi.clientConfig.mockResolvedValue({ status: 'ok', body: golden('ios') });
    const storage = memStorage();
    const r1 = await mount(new HydratedKeyValueStore(storage));
    await signIn('u1', 'o1');
    await flush();
    expect(storage.data.get(CACHE_KEY)).toBeTruthy();
    act(() => r1.unmount());

    mockApi.clientConfig.mockRejectedValue(Object.assign(new Error('offline'), { status: undefined }));
    await mount(new HydratedKeyValueStore(storage));
    await signIn('u1', 'o1');
    await flush();
    expect(latest.features['module.meetings']).toBe(false);
    expect(latest.state.source).toBe('cache');
    expect(latest.state.lastError).toBe('network');
  });

  it('a different user or organisation never sees the previous identity’s cached configuration', async () => {
    const storage = memStorage({ [CACHE_KEY]: JSON.stringify({ v: 1, identity: 'u1:o1', fetchedAt: Date.now(), raw: golden('ios') }) });
    mockApi.clientConfig.mockRejectedValue(new Error('offline'));
    await mount(new HydratedKeyValueStore(storage));
    await signIn('u2', 'o2');
    await flush();
    expect(latest.features['module.meetings']).toBe(true); // defaults, not tenant 1's kill switch
    expect(storage.data.get(CACHE_KEY)).toBeUndefined();
  });

  it('organisation switch drops the old config and fetches for the new identity', async () => {
    mockApi.clientConfig.mockResolvedValueOnce({ status: 'ok', body: golden('ios') });
    await mount(new HydratedKeyValueStore(memStorage()));
    await signIn('u1', 'o1');
    await flush();
    expect(latest.features['module.meetings']).toBe(false);
    mockApi.clientConfig.mockImplementation(() => new Promise(() => {})); // second org's answer never arrives
    await signIn('u1', 'o2');
    await flush();
    expect(latest.features['module.meetings']).toBe(true);
    expect(mockApi.clientConfig).toHaveBeenCalledTimes(2);
    expect(mockApi.clientConfig.mock.calls[1][0].etag).toBeNull(); // not the previous org's etag
  });

  it('sign-out clears the cache and returns to catalogue defaults', async () => {
    mockApi.clientConfig.mockResolvedValue({ status: 'ok', body: golden('ios') });
    const storage = memStorage();
    await mount(new HydratedKeyValueStore(storage));
    await signIn('u1', 'o1');
    await flush();
    await signOutNow();
    await flush();
    expectCatalogueDefaults();
    expect(storage.data.get(CACHE_KEY)).toBeUndefined();
  });

  it('refuses another platform’s payload (wrong storeUrl + wrong platform) and keeps the defaults', async () => {
    const platform = currentPlatform();
    const other = platform === 'ios' ? 'android' : 'ios';
    const body = golden(other);
    const warn = jest.spyOn(console, 'warn').mockImplementation(() => {});
    try {
      mockApi.clientConfig.mockResolvedValue({ status: 'ok', body });
      const storage = memStorage();
      await mount(new HydratedKeyValueStore(storage));
      await signIn('u1', 'o1');
      await flush();
      expect(latest.state.lastError).toBe('invalid_response');
      // `version.storeUrl` allow-list is validated before the root platform refine, so a cross-store link is the
      // first reported issue; this warning is the EXPECTED behaviour of refusing the payload, not a test defect.
      expect(warn).toHaveBeenCalledWith('featureControl:response_invalid', { reason: 'invalid configuration at version.storeUrl' });
      expectCatalogueDefaults();
      expect(latest.version.policy).toBeNull();
      expect(storage.data.get(CACHE_KEY)).toBeUndefined();
    } finally {
      warn.mockRestore();
    }
  });

  it('refuses a same-platform payload whose version.storeUrl is outside this platform’s allow-list', async () => {
    const platform = currentPlatform();
    const wrongHostUrl = platform === 'ios' ? 'https://play.google.com/store/apps/details?id=x' : 'https://apps.apple.com/app/id1';
    for (const storeUrl of [wrongHostUrl, 'https://evil.example/update', 'http://play.google.com/store/apps/details?id=x']) {
      const body = golden(platform);
      body.version = { ...body.version, storeUrl };
      const warn = jest.spyOn(console, 'warn').mockImplementation(() => {});
      try {
        mockApi.clientConfig.mockResolvedValue({ status: 'ok', body });
        const storage = memStorage();
        const r = await mount(new HydratedKeyValueStore(storage));
        await signIn('u1', 'o1');
        await flush();
        expect(latest.state.lastError).toBe('invalid_response');
        expect(latest.version.policy).toBeNull(); // no policy (and no store link) reaches the UI
        expectCatalogueDefaults();
        expect(storage.data.get(CACHE_KEY)).toBeUndefined();
        expect(warn).toHaveBeenCalledWith('featureControl:response_invalid', { reason: 'invalid configuration at version.storeUrl' });
        for (const call of warn.mock.calls) expect(JSON.stringify(call)).not.toContain(storeUrl);
        act(() => r.unmount());
        mounted.splice(mounted.indexOf(r), 1);
        await signOutNow();
      } finally {
        warn.mockRestore();
      }
    }
  });

  it('an omitted feature falls back to its catalogue fallback (feature.mail.external stays OFF even with module.mail ON)', async () => {
    const platform = currentPlatform();
    const body = golden(platform);
    body.features['module.mail'] = true;
    body.killSwitches = body.killSwitches.filter((k: string) => k !== 'module.mail' && k !== 'feature.mail.external');
    delete body.features['feature.mail.external'];
    mockApi.clientConfig.mockResolvedValue({ status: 'ok', body });
    await mount(new HydratedKeyValueStore(memStorage()));
    await signIn('u1', 'o1');
    await flush();
    expect(latest.state.lastError).toBeNull();
    expect(latest.features['module.mail']).toBe(true);
    expect(latest.features['feature.mail.external']).toBe(false);
  });

  it('a corrupt cache entry is discarded and the app behaves as if there were none', async () => {
    mockApi.clientConfig.mockRejectedValue(new Error('offline'));
    const storage = memStorage({ [CACHE_KEY]: '{not json' });
    await mount(new HydratedKeyValueStore(storage));
    await signIn('u1', 'o1');
    await flush();
    expectCatalogueDefaults();
    expect(storage.data.get(CACHE_KEY)).toBeUndefined();
  });

  it('an unknown runtime or version never restricts (mass-lockout guard)', async () => {
    const body = golden('ios');
    body.version = { ...body.version, minimum: '9.0.0', enforcement: 'restrict', state: 'update_required' };
    mockApi.clientConfig.mockResolvedValue({ status: 'ok', body });
    await mount(new HydratedKeyValueStore(memStorage()), adapter({ nativeAppVersion: () => null, runtimeVersion: () => null }));
    await signIn('u1', 'o1');
    await flush();
    expect(latest.version.state).toBe('unknown');
  });

  it('computes the version verdict LOCALLY: a cached "update required" disappears once the binary is new enough', async () => {
    const body = golden('ios');
    body.version = { ...body.version, minimum: '1.3.0', enforcement: 'restrict', state: 'update_required' };
    mockApi.clientConfig.mockResolvedValue({ status: 'ok', body });
    await mount(new HydratedKeyValueStore(memStorage()), adapter({ nativeAppVersion: () => '1.2.0' }));
    await signIn('u1', 'o1');
    await flush();
    expect(latest.version.state).toBe('update_required');
    mockApi.clientConfig.mockClear();
    await mount(new HydratedKeyValueStore(memStorage({ [CACHE_KEY]: JSON.stringify({ v: 1, identity: 'u1:o1', fetchedAt: Date.now(), raw: body }) })), adapter({ nativeAppVersion: () => '1.3.0' }));
    await signIn('u9', 'o9'); // flip identity so the effect re-runs on the new tree
    await signIn('u1', 'o1');
    await flush();
    expect(latest.version.state).not.toBe('update_required');
  });
});
