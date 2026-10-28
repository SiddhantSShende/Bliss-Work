import { Text } from 'react-native';
import { act, create } from 'react-test-renderer';
import { ChatsListScreen } from '../ChatsListScreen';
jest.mock('lucide-react-native', () => new Proxy({}, { get: () => () => null }));

jest.mock('react-native-safe-area-context', () => ({ useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }) }));
jest.mock('../../../theme/ThemeProvider', () => {
  const colors = require('../../../theme/themes').paletteFor('dominant', 'dark');
  return { useThemeColors: () => colors, useAppTheme: () => ({ colors, isDark: true }) };
});
jest.mock('../../../hooks/useNotifications', () => ({ useNotifications: () => ({ data: [] }) }));
jest.mock('../../../hooks/useResetOnTabLeave', () => ({ useResetOnTabLeave: () => undefined }));
jest.mock('../../../components/Logo', () => ({ Logo: () => null }));
jest.mock('../NotificationsSheet', () => ({ NotificationsSheet: () => null }));
const view = (name: string) => () => require('react').createElement(require('react-native').Text, null, `view:${name}`);
jest.mock('../ChatsTabView', () => ({ ChatsTabView: () => view('chats')() }));
jest.mock('../ChannelsTabView', () => ({ ChannelsTabView: () => view('channels')() }));
jest.mock('../MailTabView', () => ({ MailTabView: () => view('mail')() }));

const navigation = { navigate: jest.fn(), setParams: jest.fn(), getParent: jest.fn() };
const render = () => {
  let r!: ReturnType<typeof create>;
  act(() => {
    const props = { navigation, route: { params: undefined } } as unknown as Parameters<typeof ChatsListScreen>[0];
    r = create(<ChatsListScreen {...props} />);
  });
  return r;
};
const press = (r: ReturnType<typeof create>, label: string) => act(() => r.root.findByProps({ accessibilityLabel: label }).props.onPress());

describe('Chats header', () => {
  beforeEach(() => jest.clearAllMocks());

  it('has no menu button: the title group (logo + title) holds nothing pressable, and nothing navigates to More', () => {
    const r = render();
    const title = r.root.findAllByType(Text).find((t) => t.props.children === 'Chats' && (t.props.style as { fontSize?: number })?.fontSize === 22)!;
    const group = title.parent!; // the brand row: [logo, title]
    expect(group.findAll((n) => typeof n.props.onPress === 'function')).toHaveLength(0);
    expect(navigation.getParent).not.toHaveBeenCalled();
    expect(navigation.navigate).not.toHaveBeenCalled();
  });

  it('keeps search: it opens and closes', () => {
    const r = render();
    press(r, 'Search');
    expect(r.root.findAllByProps({ placeholder: 'Search chats...' }).length).toBeGreaterThan(0);
    press(r, 'Close search');
    expect(r.root.findAllByProps({ placeholder: 'Search chats...' })).toHaveLength(0);
  });

  it('keeps the segments: Channels switches the view', () => {
    const r = render();
    expect(JSON.stringify(r.toJSON())).toContain('view:chats');
    let node: ReturnType<typeof r.root.findAllByType>[number] | null = r.root.findAllByType(Text).find((t) => t.props.children === 'Channels') ?? null;
    while (node && typeof node.props.onPress !== 'function') node = node.parent;
    const channels = node!;
    act(() => channels.props.onPress());
    expect(JSON.stringify(r.toJSON())).toContain('view:channels');
  });
});
