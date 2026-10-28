import { act, create, type ReactTestInstance } from 'react-test-renderer';
import { QuickRow, QuickSeparator } from '../QuickRow';
import { QUICK_SEARCH_PLACEHOLDER, QuickSearch } from '../QuickSearch';
import { QUICK_TABS, QuickTabs } from '../QuickTabs';
import type { QuickMode } from '../quickLinks';

jest.mock('expo-linear-gradient', () => {
  const { View } = require('react-native');
  return { LinearGradient: (p: { colors: string[] }) => <View testID="gradient" colors={p.colors} /> };
});
jest.mock('lucide-react-native', () => {
  const { View } = require('react-native');
  return new Proxy({}, { get: (_t, name: string) => (p: { color?: string }) => <View testID={`icon:${name}`} color={p.color} /> });
});
jest.mock('../../theme/ThemeProvider', () => ({
  useAppTheme: () => ({ isDark: true }),
  useThemeColors: () => require('../../theme/themes').paletteFor('mossVelvet', 'dark'),
}));
const colors = require('../../theme/themes').paletteFor('mossVelvet', 'dark');

let r!: ReturnType<typeof create>;
const show = (el: React.ReactElement) => act(() => void (r = create(el)));
afterEach(() => act(() => r?.unmount()));
const flat = (n: ReactTestInstance) => Object.assign({}, ...[typeof n.props.style === 'function' ? n.props.style({ pressed: false }) : n.props.style].flat(3).filter(Boolean)) as Record<string, any>;
const host = (type: string) => r.root.findAll((n) => (n.type as unknown) === type);
const icons = () => r.root.findAll((n) => typeof n.type === 'string' && String(n.props.testID).startsWith('icon:')).map((n) => n.props.testID as string);
const texts = () => host('Text').map((n) => [n.props.children].flat(5).join(''));
const byLabel = (l: string) => r.root.findAll((n) => typeof n.props.onPress === 'function' && n.props.accessibilityLabel === l && typeof n.type === 'string' ? true : typeof n.props.onPress === 'function' && n.props.accessibilityLabel === l);

describe('QuickSearch', () => {
  it('uses the Quick Access placeholder and a search icon', () => {
    show(<QuickSearch value="" onChangeText={jest.fn()} />);
    const input = host('TextInput')[0]!;
    expect(input.props.placeholder).toBe('Type a name, channel or task...');
    expect(QUICK_SEARCH_PLACEHOLDER).toBe('Type a name, channel or task...');
    expect(icons()).toContain('icon:Search');
  });

  it('shows the clear button only when there is text', () => {
    show(<QuickSearch value="" onChangeText={jest.fn()} />);
    expect(byLabel('Clear search')).toHaveLength(0);
    act(() => r.update(<QuickSearch value="design" onChangeText={jest.fn()} />));
    expect(byLabel('Clear search').length).toBeGreaterThan(0);
  });

  it('clear empties the query and does nothing else', () => {
    const onChange = jest.fn();
    show(<QuickSearch value="design" onChangeText={onChange} />);
    act(() => byLabel('Clear search')[0]!.props.onPress());
    expect(onChange).toHaveBeenCalledTimes(1);
    expect(onChange).toHaveBeenCalledWith('');
  });

  it('passes typing through', () => {
    const onChange = jest.fn();
    show(<QuickSearch value="" onChangeText={onChange} />);
    act(() => host('TextInput')[0]!.props.onChangeText('abc'));
    expect(onChange).toHaveBeenCalledWith('abc');
  });
});

describe('QuickTabs', () => {
  it('has exactly Chats, Channel and Task, in that order, each with an icon', () => {
    expect(QUICK_TABS.map((t) => [t.mode, t.label])).toEqual([['chat', 'Chats'], ['channel', 'Channel'], ['task', 'Task']]);
    show(<QuickTabs mode="chat" onChange={jest.fn()} />);
    expect(texts()).toEqual(['Chats', 'Channel', 'Task']);
    expect(icons()).toEqual(['icon:MessageCircle', 'icon:Users', 'icon:CheckSquare']);
  });

  it('marks only the current tab as selected, and tints it with the accent while the others stay muted', () => {
    show(<QuickTabs mode="channel" onChange={jest.fn()} />);
    const tabs = r.root.findAll((n) => n.props.accessibilityRole === 'tab' && typeof n.props.onPress === 'function');
    const unique = tabs.filter((n, i, a) => a.findIndex((m) => m.props.accessibilityLabel === n.props.accessibilityLabel) === i);
    expect(unique.map((n) => n.props.accessibilityState.selected)).toEqual([false, true, false]);
    const tints = Object.fromEntries(host('Text').map((t) => [t.props.children, flat(t).color]));
    expect(tints.Channel).toBe(colors.accent);
    expect(tints.Chats).toBe(colors.muted);
    expect(tints.Task).toBe(colors.muted);
    expect(icons().length).toBe(3);
  });

  it('gives all three tabs the same width', () => {
    show(<QuickTabs mode="chat" onChange={jest.fn()} />);
    const tabs = r.root.findAll((n) => typeof n.type === 'string' && n.props.accessibilityRole === 'tab');
    expect(tabs).toHaveLength(3);
    expect(tabs.map((t) => flat(t).flex)).toEqual([1, 1, 1]);
  });

  it('draws the underline bar under the selected tab only', () => {
    show(<QuickTabs mode="task" onChange={jest.fn()} />);
    const bars = host('View').filter((n) => flat(n).height === 3 && flat(n).width === 28);
    expect(bars).toHaveLength(1);
  });

  it('draws one glass highlight behind the tabs once it has a width, as wide as a tab', () => {
    show(<QuickTabs mode="chat" onChange={jest.fn()} />);
    const capsule = r.root.findAll((n) => n.props.accessibilityRole === 'tablist' && typeof n.props.onLayout === 'function')[0]!;
    expect(r.root.findAllByProps({ testID: 'gradient' })).toHaveLength(0); // nothing to size it by yet
    act(() => capsule.props.onLayout({ nativeEvent: { layout: { width: 332, height: 84 } } }));
    expect(r.root.findAllByProps({ testID: 'gradient' }).length).toBeGreaterThan(0);
    const highlights = host('View').filter((n) => flat(n).position === 'absolute' && flat(n).height === 70);
    expect(highlights).toHaveLength(1);
    // (332 - 2 border - 2 * 6 padding - 2 * 6 gap) / 3
    expect(flat(highlights[0]!).width).toBeCloseTo((332 - 2 - 12 - 12) / 3, 5);
    expect(highlights[0]!.props.pointerEvents).toBe('none'); // never swallows a tap meant for a tab
  });

  it('reports the tapped tab', () => {
    const onChange = jest.fn<void, [QuickMode]>();
    show(<QuickTabs mode="chat" onChange={onChange} />);
    act(() => byLabel('Task')[0]!.props.onPress());
    expect(onChange).toHaveBeenCalledWith('task');
    act(() => byLabel('Channel')[0]!.props.onPress());
    expect(onChange).toHaveBeenLastCalledWith('channel');
  });
});

describe('QuickRow', () => {
  const Lead = () => null;
  it('shows the title and the description only when there is one', () => {
    show(<QuickRow role="radio" selected={false} onPress={jest.fn()} lead={<Lead />} title="Ops" subtitle="Channel • 4 members" />);
    expect(texts()).toEqual(['Ops', 'Channel • 4 members']);
    act(() => r.update(<QuickRow role="radio" selected={false} onPress={jest.fn()} lead={<Lead />} title="Ops" subtitle={null} />));
    expect(texts()).toEqual(['Ops']);
  });

  it('has a right arrow, which becomes a check once picked', () => {
    show(<QuickRow role="radio" selected={false} onPress={jest.fn()} lead={<Lead />} title="Ops" />);
    expect(icons()).toEqual(['icon:ChevronRight']);
    act(() => r.update(<QuickRow role="radio" selected onPress={jest.fn()} lead={<Lead />} title="Ops" />));
    expect(icons()).toEqual(['icon:Check']);
  });

  it('highlights the picked row — and a pressed one — but not an idle, unpicked one', () => {
    const rowStyle = (pressed: boolean) => {
      const pressable = r.root.findAll((n) => typeof n.props.style === 'function')[0]!;
      return Object.assign({}, ...[pressable.props.style({ pressed })].flat(3).filter(Boolean)) as Record<string, any>;
    };
    show(<QuickRow role="radio" selected={false} onPress={jest.fn()} lead={<Lead />} title="Ops" />);
    expect(rowStyle(false).backgroundColor).toBeUndefined();
    expect(rowStyle(true).backgroundColor).toMatch(/^rgba\(/);
    act(() => r.update(<QuickRow role="radio" selected onPress={jest.fn()} lead={<Lead />} title="Ops" />));
    expect(rowStyle(false).backgroundColor).toMatch(/^rgba\(/);
  });

  it('calls back on press and exposes the radio/checkbox state', () => {
    const onPress = jest.fn();
    show(<QuickRow role="checkbox" selected onPress={onPress} lead={<Lead />} title="Asha" subtitle="Online" />);
    const p = r.root.findAll((n) => typeof n.type === 'string' && typeof n.props.onPress === 'function' || (typeof n.props.onPress === 'function' && n.props.accessibilityRole))[0]!;
    const hostP = r.root.findAll((n) => typeof n.type === 'string' && n.props.accessible !== undefined && n.props.accessibilityRole === 'checkbox')[0]!;
    act(() => p.props.onPress());
    expect(onPress).toHaveBeenCalledTimes(1);
    expect(p.props.accessibilityState).toEqual({ checked: true });
    expect(p.props.accessibilityLabel).toBe('Asha, Online');
    expect(hostP).toBeDefined();
  });

  it('a custom trailing marker replaces the default one', () => {
    show(<QuickRow role="checkbox" selected={false} onPress={jest.fn()} lead={<Lead />} title="A" trailing={<Lead />} />);
    expect(icons()).toEqual([]);
  });

  it('separators are hairlines', () => {
    show(<QuickSeparator />);
    expect(flat(host('View')[0]!).height).toBeLessThanOrEqual(2);
  });
});
