import { Vibration, View } from 'react-native';
import { act, create } from 'react-test-renderer';
import { REPLY_TRIGGER_PX, SWIPE_SLOP_PX } from '../../lib/swipeReply';
import { SwipeToReply } from '../SwipeToReply';
import { drag as rawDrag, horizontal, vertical } from '../../test-utils/touch';

jest.mock('lucide-react-native', () => new Proxy({}, { get: () => () => null }));
jest.mock('../../theme/ThemeProvider', () => {
  const colors = require('../../theme/themes').paletteFor('dominant', 'dark');
  return { useThemeColors: () => colors };
});

/** Animated updates the view on every move: run the whole gesture inside act. */
const drag = (...args: Parameters<typeof rawDrag>): ReturnType<typeof rawDrag> => {
  let out!: ReturnType<typeof rawDrag>;
  act(() => {
    out = rawDrag(...args);
  });
  return out;
};

function setup(enabled = true) {
  const onReply = jest.fn();
  let r!: ReturnType<typeof create>;
  act(() => {
    r = create(
      <SwipeToReply enabled={enabled} onReply={onReply}>
        <View testID="bubble" />
      </SwipeToReply>,
    );
  });
  const handlers = r.root.findAll((n) => typeof n.props.onMoveShouldSetResponder === 'function')[0]!.props;
  return { r, handlers, onReply };
}

beforeEach(() => {
  jest.spyOn(Vibration, 'vibrate').mockImplementation(() => undefined);
  (Vibration.vibrate as jest.Mock).mockClear(); // a spy on an already-spied method keeps its old calls
});
afterEach(() => jest.restoreAllMocks());

describe('swipe right to reply', () => {
  it('a long horizontal swipe, released, replies — once', () => {
    const { handlers, onReply } = setup();
    const res = drag(handlers, horizontal(SWIPE_SLOP_PX + REPLY_TRIGGER_PX + 40));
    expect(res.claimed).toBe(true);
    expect(onReply).toHaveBeenCalledTimes(1);
  });

  it('gives a single tick of haptic feedback as it becomes armed, not on every move', () => {
    const { handlers } = setup();
    drag(handlers, horizontal(SWIPE_SLOP_PX + REPLY_TRIGGER_PX + 80, 30));
    expect(Vibration.vibrate).toHaveBeenCalledTimes(1);
  });

  it('a small horizontal movement does nothing: no claim, no reply', () => {
    const { handlers, onReply } = setup();
    const res = drag(handlers, horizontal(SWIPE_SLOP_PX - 4));
    expect(res.claimed).toBe(false);
    expect(onReply).not.toHaveBeenCalled();
  });

  it('a swipe that starts but stops short of the threshold springs back without replying', () => {
    const { handlers, onReply } = setup();
    const res = drag(handlers, horizontal(SWIPE_SLOP_PX + REPLY_TRIGGER_PX - 20));
    expect(res.claimed).toBe(true);
    expect(onReply).not.toHaveBeenCalled();
  });

  it('a vertical scroll (even a crooked one) is never claimed, so the list keeps scrolling', () => {
    const { handlers, onReply } = setup();
    const res = drag(handlers, vertical(300, 40));
    expect(res.claimed).toBe(false);
    expect(onReply).not.toHaveBeenCalled();
  });

  it('a swipe to the left is never claimed', () => {
    const { handlers, onReply } = setup();
    const res = drag(handlers, horizontal(-(SWIPE_SLOP_PX + REPLY_TRIGGER_PX + 40)));
    expect(res.claimed).toBe(false);
    expect(onReply).not.toHaveBeenCalled();
  });

  it('if the system takes the gesture away mid-swipe, nothing replies', () => {
    const { handlers, onReply } = setup();
    const res = drag(handlers, horizontal(SWIPE_SLOP_PX + REPLY_TRIGGER_PX + 40), 'terminate');
    expect(res.claimed).toBe(true);
    expect(onReply).not.toHaveBeenCalled();
  });

  it('does nothing when switched off (selecting messages, deleted messages)', () => {
    const { handlers, onReply } = setup(false);
    const res = drag(handlers, horizontal(300));
    expect(res.claimed).toBe(false);
    expect(onReply).not.toHaveBeenCalled();
  });

  it('keeps the gesture once it has it — the list must not steal a swipe already under way', () => {
    const { handlers } = setup();
    expect(handlers.onResponderTerminationRequest!({})).toBe(false);
  });

  it('renders its content', () => {
    const { r } = setup();
    expect(r.root.findAllByProps({ testID: 'bubble' }).length).toBeGreaterThan(0);
  });
});
