import { act, create } from 'react-test-renderer';
import { MessageRow } from '../MessageRow';

jest.mock('lucide-react-native', () => new Proxy({}, { get: () => () => null }));
jest.mock('../../theme/ThemeProvider', () => {
  const colors = require('../../theme/themes').paletteFor('dominant', 'dark');
  return { useThemeColors: () => colors };
});

// The conversation lists are inverted, so a row that REMOUNTS when selection starts (images reloading and
// re-measuring, text re-laying out) makes the whole conversation visibly jump. The bubble is replaced by a probe
// that counts its mounts and unmounts, so a rebuilt row cannot pass unnoticed.
const probe = { mounts: 0, unmounts: 0 };
jest.mock('../MessageBubble', () => {
  const { useEffect: effect } = require('react');
  const { Text: T } = require('react-native');
  return {
    LONG_PRESS_MS: 350,
    MessageBubble: () => {
      effect(() => {
        probe.mounts += 1;
        return () => {
          probe.unmounts += 1;
        };
      }, []);
      return <T>bubble</T>;
    },
  };
});

const element = (selectionMode: boolean, selected = false, withSwipe = true) => (
  <MessageRow
    message={{ body: 'hello' }}
    mine={false}
    time="10:00"
    isResolved
    reactions={[]}
    onToggleReaction={jest.fn()}
    selectionMode={selectionMode}
    selected={selected}
    onToggleSelected={jest.fn()}
    onLongPress={jest.fn()}
    onSwipeReply={withSwipe ? jest.fn() : undefined}
  />
);

beforeEach(() => {
  probe.mounts = 0;
  probe.unmounts = 0;
});

describe('selecting a message does not rebuild its row', () => {
  for (const withSwipe of [true, false]) {
    it(`mounts the bubble once across start, tick, untick and end of a selection (swipe-to-reply ${withSwipe ? 'on' : 'off'})`, () => {
      let r!: ReturnType<typeof create>;
      act(() => {
        r = create(element(false, false, withSwipe));
      });
      act(() => r.update(element(true, false, withSwipe)));
      act(() => r.update(element(true, true, withSwipe)));
      act(() => r.update(element(true, false, withSwipe)));
      act(() => r.update(element(false, false, withSwipe)));
      expect(probe).toEqual({ mounts: 1, unmounts: 0 });
      act(() => r.unmount());
      expect(probe).toEqual({ mounts: 1, unmounts: 1 });
    });
  }
});

