import { act, create } from 'react-test-renderer';
import { Text } from 'react-native';
import { BottomTabBarHeightContext } from '@react-navigation/bottom-tabs';
import { aboveBar, behindBar, padForBar, useBarInset } from '../barInset';

describe('padForBar', () => {
  it('adds the bar height to the bottom padding the list already has, and keeps its other styles', () => {
    expect(padForBar({ paddingBottom: 24, paddingHorizontal: 16 }, 100)).toEqual({ paddingBottom: 124, paddingHorizontal: 16 });
  });
  it('counts vertical padding, or all-round padding, as the existing bottom padding', () => {
    expect(padForBar({ paddingVertical: 12 }, 100).paddingBottom).toBe(112);
    expect(padForBar({ padding: 8 }, 100).paddingBottom).toBe(108);
    expect(padForBar({ padding: 8, paddingVertical: 12, paddingBottom: 20 }, 100).paddingBottom).toBe(120); // most specific wins
  });
  it('works with no padding at all, with an array of styles, and with nothing', () => {
    expect(padForBar({ gap: 4 }, 100)).toEqual({ gap: 4, paddingBottom: 100 });
    expect(padForBar([{ paddingBottom: 10 }, { paddingTop: 30 }], 100)).toEqual({ paddingBottom: 110, paddingTop: 30 });
    expect(padForBar(undefined, 100)).toEqual({ paddingBottom: 100 });
  });
  it('adds nothing where there is no bar', () => {
    expect(padForBar({ paddingBottom: 24 }, 0).paddingBottom).toBe(24);
  });
});

describe('screen options', () => {
  it('"above the bar" ends the screen above the bar, on a transparent background', () => {
    expect(aboveBar(96).contentStyle).toEqual({ backgroundColor: 'transparent', paddingBottom: 96 });
  });
  it('"behind the bar" lets the screen run under it: no bottom padding', () => {
    expect(behindBar.contentStyle).toEqual({ backgroundColor: 'transparent' });
    expect('paddingBottom' in behindBar.contentStyle).toBe(false);
  });
});

describe('useBarInset', () => {
  const Probe = () => <Text>{String(useBarInset())}</Text>;
  const read = (value?: number) => {
    let r!: ReturnType<typeof create>;
    act(() => {
      r = create(value === undefined ? <Probe /> : <BottomTabBarHeightContext.Provider value={value}><Probe /></BottomTabBarHeightContext.Provider>);
    });
    const out = (r.root.findByType(Text as never).props.children as string);
    act(() => r.unmount());
    return out;
  };
  it("is the tab bar's height inside the tabs", () => expect(read(96)).toBe('96'));
  it('is 0 outside the tabs, or when the bar is hidden', () => {
    expect(read()).toBe('0');
    expect(read(0)).toBe('0');
  });
});
