jest.mock('@react-native-async-storage/async-storage', () => ({ __esModule: true, default: { getItem: jest.fn(), setItem: jest.fn(), removeItem: jest.fn() } }));
import { AppState } from 'react-native';
import { act, create } from 'react-test-renderer';
import { registerBusySource } from '../busyRegistry';
import { UpdateProvider, useUpdates, type UpdateContextValue } from '../UpdateProvider';
import type { UpdatesAdapter } from '../updatesAdapter';

const mockCalls = { direct: { getSnapshot: () => ({ phase: 'idle' as string }) }, room: { busy: false } };
jest.mock('../../calls/CallProvider', () => ({ useCalls: () => mockCalls }));

const adapter = (): UpdatesAdapter & { check: jest.Mock; fetch: jest.Mock; reload: jest.Mock } => ({
  canUpdate: true,
  runtimeVersion: () => '1',
  nativeAppVersion: () => '1.0.0',
  describe: () => ({ updateId: null, channel: null, isEmbeddedLaunch: true }),
  check: jest.fn(async () => ({ actionable: true, isRollBackToEmbedded: false })),
  fetch: jest.fn(async () => ({ downloaded: true, isRollBackToEmbedded: false })),
  reload: jest.fn(async () => {}),
});

let ctx: UpdateContextValue;
const Probe = () => {
  ctx = useUpdates();
  return null;
};
const mount = async (a: UpdatesAdapter) => {
  let r!: ReturnType<typeof create>;
  await act(async () => {
    r = create(<UpdateProvider adapter={a}><Probe /></UpdateProvider>);
  });
  return r;
};

beforeEach(() => {
  mockCalls.direct.getSnapshot = () => ({ phase: 'idle' });
  mockCalls.room.busy = false;
});

describe('UpdateProvider', () => {
  it('checks and downloads on mount but never reloads by itself', async () => {
    const a = adapter();
    await mount(a);
    expect(ctx.state.status).toBe('ready');
    expect(a.reload).not.toHaveBeenCalled();
  });

  it('does not even check while a direct call is active', async () => {
    mockCalls.direct.getSnapshot = () => ({ phase: 'connected' });
    const a = adapter();
    await mount(a);
    expect(a.check).not.toHaveBeenCalled();
  });

  it('does not check while a meeting (room call) is active', async () => {
    mockCalls.room.busy = true;
    const a = adapter();
    await mount(a);
    expect(a.check).not.toHaveBeenCalled();
  });

  it('apply is refused while an upload (registered busy source) is in flight, and goes through afterwards', async () => {
    const a = adapter();
    await mount(a);
    const release = registerBusySource('chat-attachment-send');
    let res = '';
    await act(async () => void (res = await ctx.apply()));
    expect(res).toBe('busy');
    expect(a.reload).not.toHaveBeenCalled();
    release();
    await act(async () => void (res = await ctx.apply()));
    expect(res).toBe('reloading');
    expect(a.reload).toHaveBeenCalledTimes(1);
  });

  it('apply is refused during a call as well', async () => {
    const a = adapter();
    await mount(a);
    mockCalls.direct.getSnapshot = () => ({ phase: 'connected' });
    let res = '';
    await act(async () => void (res = await ctx.apply()));
    expect(res).toBe('busy');
  });

  it('returning to the foreground triggers a (throttled) re-check', async () => {
    let listener: (s: string) => void = () => {};
    const spy = jest.spyOn(AppState, 'addEventListener').mockImplementation(((_: string, l: (s: string) => void) => {
      listener = l;
      return { remove: () => {} };
    }) as never);
    const a = adapter();
    a.check.mockResolvedValue({ actionable: false, isRollBackToEmbedded: false });
    await mount(a);
    expect(a.check).toHaveBeenCalledTimes(1);
    await act(async () => listener('active'));
    expect(a.check).toHaveBeenCalledTimes(1); // inside the 15-minute throttle
    spy.mockRestore();
  });

  it('is inert on a build without expo-updates', async () => {
    const a = { ...adapter(), canUpdate: false };
    await mount(a);
    expect(ctx.state.status).toBe('unsupported');
    expect(a.check).not.toHaveBeenCalled();
  });
});
