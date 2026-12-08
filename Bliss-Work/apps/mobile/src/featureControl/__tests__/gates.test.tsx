import { Linking, Text } from 'react-native';
import { act, create, type ReactTestInstance } from 'react-test-renderer';
import { signOut } from '../../services/auth';
import { StaticMobileFeatureControl } from '../context';
import { FeatureGate, gated } from '../gates';
import { UpdateRequiredGate } from '../UpdateRequiredGate';
import { ConfigBanner } from '../ConfigBanner';
import { UpdatesContext, type UpdateContextValue } from '../../updates/updatesContext';
import type { UpdateState } from '../../updates/updateManager';

jest.mock('lucide-react-native', () => new Proxy({}, { get: () => () => null }));
jest.mock('../../theme/ThemeProvider', () => {
  const colors = require('../../theme/themes').paletteFor('dominant', 'dark');
  return { useThemeColors: () => colors };
});
jest.mock('../../services/auth', () => ({ signOut: jest.fn(async () => {}) }));
const mockApi = {};
jest.mock('@taskboard/app/lib/runtime', () => ({ useRuntime: () => ({ api: mockApi }) }));

const texts = (r: ReturnType<typeof create>) => r.root.findAll((n) => (n.type as unknown) === 'Text').map((t) => [t.props.children].flat(Infinity).join(''));
const byLabel = (r: ReturnType<typeof create>, label: string): ReactTestInstance | undefined =>
  r.root.findAll((n) => n.props.accessibilityLabel === label && typeof n.props.onPress === 'function')[0];
const pressableWithText = (r: ReturnType<typeof create>, label: string): ReactTestInstance | undefined =>
  r.root.findAll((n) => typeof n.props.onPress === 'function' && n.findAll((c) => (c.type as unknown) === 'Text' && [c.props.children].flat(Infinity).join('') === label).length > 0)[0];

const Real = ({ navigation }: { navigation?: unknown }) => <Text>{navigation ? 'REAL-SCREEN' : 'REAL-SCREEN'}</Text>;

describe('gated screens (module kill switches)', () => {
  it('renders the screen when its module is on', () => {
    const G = gated(Real, 'module.tasks');
    let r!: ReturnType<typeof create>;
    act(() => {
      r = create(<StaticMobileFeatureControl><G /></StaticMobileFeatureControl>);
    });
    expect(texts(r)).toContain('REAL-SCREEN');
  });

  it('renders a calm unavailable state — not the screen, not a crash — when the module is off (direct navigation lands here too)', () => {
    const G = gated(Real, 'module.tasks');
    let r!: ReturnType<typeof create>;
    act(() => {
      r = create(<StaticMobileFeatureControl overrides={{ features: { 'module.tasks': false } }}><G /></StaticMobileFeatureControl>);
    });
    expect(texts(r)).not.toContain('REAL-SCREEN');
    expect(texts(r)).toContain('This section is temporarily unavailable');
    expect(r.root.findAll((n) => n.props.accessibilityRole === 'alert').length).toBeGreaterThan(0);
  });

  it('offers a way out (Back to home) that navigates on the parent tab navigator', () => {
    const navigate = jest.fn();
    const navigation = { getParent: () => ({ navigate }), navigate: jest.fn() };
    const G = gated(Real, 'module.meetings');
    let r!: ReturnType<typeof create>;
    act(() => {
      r = create(<StaticMobileFeatureControl overrides={{ features: { 'module.meetings': false } }}><G navigation={navigation} /></StaticMobileFeatureControl>);
    });
    act(() => byLabel(r, 'Back to home')!.props.onPress());
    expect(navigate).toHaveBeenCalledWith('Home');
  });

  it('memoises the wrapper so React Navigation never sees a new component type per render', () => {
    expect(gated(Real, 'module.tasks')).toBe(gated(Real, 'module.tasks'));
    expect(gated(Real, 'module.tasks')).not.toBe(gated(Real, 'module.chats'));
  });

  it('with no provider at all, everything is on (tests, quick-action root)', () => {
    const G = gated(Real, 'module.tasks');
    let r!: ReturnType<typeof create>;
    act(() => {
      r = create(<G />);
    });
    expect(texts(r)).toContain('REAL-SCREEN');
  });

  it('FeatureGate hides children when off and shows the fallback', () => {
    let r!: ReturnType<typeof create>;
    act(() => {
      r = create(
        <StaticMobileFeatureControl overrides={{ features: { 'module.mail': false } }}>
          <FeatureGate feature="module.mail" fallback={<Text>FALLBACK</Text>}><Text>MAIL ROW</Text></FeatureGate>
        </StaticMobileFeatureControl>,
      );
    });
    expect(texts(r)).toEqual(['FALLBACK']);
  });
});

const policy = (over: Record<string, unknown> = {}) => ({
  recommended: '1.4.0',
  minimum: '1.3.0',
  enforcement: 'restrict' as const,
  message: null,
  storeUrl: 'https://play.google.com/store/apps/details?id=com.example',
  ...over,
});

describe('UpdateRequiredGate (mandatory store update)', () => {
  const render = (state: string, pol: ReturnType<typeof policy> | null, appVersion = '1.0.0') => {
    let r!: ReturnType<typeof create>;
    act(() => {
      r = create(
        <StaticMobileFeatureControl overrides={{ version: { state: state as never, policy: pol }, appVersion, platform: 'android' }}>
          <UpdateRequiredGate><Text>APP</Text></UpdateRequiredGate>
        </StaticMobileFeatureControl>,
      );
    });
    return r;
  };

  it.each(['ok', 'update_available', 'unknown'])('lets the app through when the verdict is %s', (state) => {
    expect(texts(render(state, policy()))).toEqual(['APP']);
  });

  it('replaces the app with update instructions when required, showing the version and the operator message', () => {
    const r = render('update_required', policy({ message: { en: 'Please update now.' } }));
    expect(texts(r)).not.toContain('APP');
    expect(texts(r)).toEqual(expect.arrayContaining(['Update BlissWork to continue', 'Please update now.', 'You are using version 1.0.0.']));
    expect(r.root.findAll((n) => n.props.testID === 'update-required').length).toBeGreaterThan(0);
  });

  it('opens only an https store URL', async () => {
    const open = jest.spyOn(Linking, 'openURL').mockResolvedValue(true);
    let r = render('update_required', policy());
    act(() => pressableWithText(r, 'Open the store page')!.props.onPress());
    expect(open).toHaveBeenCalledWith('https://play.google.com/store/apps/details?id=com.example');
    open.mockClear();
    r = render('update_required', policy({ storeUrl: 'javascript:alert(1)' }));
    expect(texts(r)).not.toContain('Open the store page');
    expect(open).not.toHaveBeenCalled();
  });

  it('can still sign out', () => {
    const r = render('update_required', policy());
    const btn = pressableWithText(r, 'Sign out')!;
    act(() => btn.props.onPress());
    expect(signOut).toHaveBeenCalledWith(mockApi);
  });
});

describe('ConfigBanner', () => {
  const idle: UpdateState = { status: 'idle', rollback: false, lastCheckedAt: null, lastError: null, failures: 0, blockedByBusy: false };
  const render = (overrides: Record<string, unknown>, update: Partial<UpdateState> = {}, apply = jest.fn(async () => 'reloading' as const)) => {
    const value: UpdateContextValue = { state: { ...idle, ...update }, check: async () => {}, apply, dismissBusyNotice: jest.fn() };
    let r!: ReturnType<typeof create>;
    act(() => {
      r = create(
        <StaticMobileFeatureControl overrides={overrides as never}>
          <UpdatesContext.Provider value={value}><ConfigBanner /></UpdatesContext.Provider>
        </StaticMobileFeatureControl>,
      );
    });
    return { r, apply, value };
  };

  it('renders nothing when there is nothing to say', () => {
    expect(render({}).r.toJSON()).toBeNull();
  });

  it('shows the operator announcement as plain text and can be dismissed', () => {
    const { r } = render({ notice: { id: 'n1', severity: 'warning', text: { en: '<b>Maintenance</b> tonight' }, expiresAt: null } });
    expect(texts(r).join(' ')).toContain('<b>Maintenance</b> tonight'); // rendered as TEXT, never interpreted as markup
    act(() => byLabel(r, 'Dismiss')!.props.onPress());
    expect(r.toJSON()).toBeNull();
  });

  it('announces a newer store version when below recommended', () => {
    const { r } = render({ version: { state: 'update_available', policy: policy({ enforcement: 'notify' }) } });
    expect(texts(r).join(' ')).toContain('A newer version of BlissWork is available in the app store.');
  });

  it('offers "Restart now" once an OTA update is downloaded, and calls apply', () => {
    const { r, apply } = render({}, { status: 'ready' });
    expect(texts(r).join(' ')).toContain('An update is ready');
    act(() => byLabel(r, 'Restart now')!.props.onPress());
    expect(apply).toHaveBeenCalled();
  });

  it('explains why it did not restart while a call/upload is in progress', () => {
    const { r } = render({}, { status: 'ready', blockedByBusy: true });
    expect(texts(r).join(' ')).toContain('Finish your call, meeting or upload first');
  });

  it('says so when the ready update is a rollback', () => {
    const { r } = render({}, { status: 'ready', rollback: true });
    expect(texts(r).join(' ')).toContain('A fix is ready to install');
  });

  it('shows nothing for download progress, errors or an unsupported build (failures are silent for users)', () => {
    for (const status of ['checking', 'downloading', 'error', 'unsupported'] as const) expect(render({}, { status }).r.toJSON()).toBeNull();
  });

  it('"Later" hides the OTA banner for this session without discarding the downloaded update', () => {
    const { r, value } = render({}, { status: 'ready' });
    act(() => byLabel(r, 'Later')!.props.onPress());
    expect(value.dismissBusyNotice).toHaveBeenCalled();
    expect(r.toJSON()).toBeNull();
  });
});
