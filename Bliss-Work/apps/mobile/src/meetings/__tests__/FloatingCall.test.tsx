import { useWindowDimensions } from 'react-native';
import { act, create, type ReactTestInstance } from 'react-test-renderer';
import { FloatingCall, __resetFloatingCallForTests } from '../FloatingCall';
import { boundsFor } from '../floatingWindow';
import { meetingUi } from '../meetingUi';
import { NAV_HEIGHT } from '../../navigation/tabBarMetrics';
import { drag } from '../../test-utils/touch';

jest.mock('lucide-react-native', () => new Proxy({}, { get: () => () => null }));
jest.mock('react-native-safe-area-context', () => ({ useSafeAreaInsets: () => ({ top: 24, bottom: 16, left: 0, right: 0 }) }));
jest.mock('../skin', () => ({ useMeetingSkin: () => ({ gradient: ['#111', '#222'], accent: '#7c3aed', accentInk: '#fff', ink: '#fff', muted: '#ccc' }) }));
jest.mock('../MeetingPip', () => {
  const { Text } = require('react-native');
  return { CallPip: () => <Text>direct-video</Text>, MeetingPip: () => <Text>room-video</Text> };
});

const direct = { phase: 'connected', peerName: 'Asha', connectedAt: Date.now() - 65_000, micOn: true, peerCamOn: false, peerSharing: false, remoteStream: undefined as unknown };
const room = { phase: 'idle', participants: [] as unknown[], micOn: true };
const mockDc = { toggleMic: jest.fn(), hangup: jest.fn(), accept: jest.fn(), decline: jest.fn() };
const mockRc = { toggleMic: jest.fn(), leave: jest.fn() };
let mockDirect: typeof direct;
let mockRoom: typeof room;
jest.mock('../../calls/CallProvider', () => ({
  useDirectCall: () => mockDirect,
  useRoomCall: () => mockRoom,
  useCalls: () => ({ direct: mockDc, room: mockRc }),
}));

const texts = (r: ReturnType<typeof create>) =>
  r.root.findAll((n) => (n.type as unknown) === 'Text').map((n) => [n.props.children].flat().filter((c) => typeof c === 'string').join(''));
const panHandlers = (r: ReturnType<typeof create>) => r.root.findAll((n) => typeof n.props.onMoveShouldSetResponder === 'function')[0]!.props;
const byLabel = (r: ReturnType<typeof create>, label: string): ReactTestInstance => r.root.findAll((n) => n.props.accessibilityLabel === label && typeof n.props.onPress === 'function')[0]!;

/** The window's current position, read from the Animated values that drive its left/top. */
function position(r: ReturnType<typeof create>): { x: number; y: number } {
  const host = r.root.findAll((n) => typeof n.props.onMoveShouldSetResponder === 'function')[0]!;
  const flat = (Array.isArray(host.props.style) ? host.props.style.flat(3) : [host.props.style]) as { left?: unknown; top?: unknown }[];
  const read = (v: any) => (typeof v === 'number' ? v : v.__getValue());
  const left = flat.find((x) => x?.left !== undefined)!.left;
  const top = flat.find((x) => x?.top !== undefined)!.top;
  return { x: read(left), y: read(top) };
}

let r!: ReturnType<typeof create>;
const mount = () => {
  act(() => {
    r = create(<FloatingCall />);
  });
};
let screen = { width: 0, height: 0 };
function Probe() {
  screen = useWindowDimensions();
  return null;
}

beforeEach(() => {
  mockDirect = { ...direct, connectedAt: Date.now() - 65_000 };
  mockRoom = { ...room };
  Object.values(mockDc).forEach((f) => f.mockClear());
  Object.values(mockRc).forEach((f) => f.mockClear());
  __resetFloatingCallForTests();
  meetingUi.reset();
  meetingUi.minimize();
  act(() => {
    create(<Probe />);
  });
});
afterEach(() => act(() => r?.unmount()));

const bounds = () => boundsFor(screen, { top: 24, bottom: 16, left: 0, right: 0 }, NAV_HEIGHT);

describe('FloatingCall (the minimized call)', () => {
  it('shows the call as a pill: who, how long, and a mic control', () => {
    mount();
    const t = texts(r);
    expect(t).toContain('Asha');
    expect(t.some((x) => /^\d{1,2}:\d{2}/.test(x))).toBe(true);
    expect(byLabel(r, 'Mute')).toBeDefined();
  });

  it('a tap returns to the full call — and only restores the view, it never touches the call', () => {
    mount();
    expect(meetingUi.get().minimized).toBe(true);
    act(() => byLabel(r, 'Return to Asha').props.onPress());
    expect(meetingUi.get().minimized).toBe(false);
    expect(mockDc.hangup).not.toHaveBeenCalled();
    expect(mockDc.accept).not.toHaveBeenCalled();
    expect(mockDc.decline).not.toHaveBeenCalled();
  });

  it('the mic button mutes without leaving the minimized view', () => {
    mount();
    act(() => byLabel(r, 'Mute').props.onPress());
    expect(mockDc.toggleMic).toHaveBeenCalledTimes(1);
    expect(meetingUi.get().minimized).toBe(true);
  });

  it('shows Unmute when the mic is off', () => {
    mockDirect = { ...mockDirect, micOn: false };
    mount();
    expect(byLabel(r, 'Unmute')).toBeDefined();
  });

  it('starts at the top-right, inside the safe area', () => {
    mount();
    const b = bounds();
    const p = position(r);
    expect(p.y).toBe(b.top);
    expect(p.x + 224).toBe(b.right);
  });

  it('can be dragged, and follows the finger', () => {
    mount();
    const before = position(r);
    act(() => {
      drag(panHandlers(r), [[-20, 0], [-60, 30], [-100, 80], [-120, 120]]);
    });
    const after = position(r);
    // dx/dy count from the move that claimed the gesture (the first, at -20,0), as in React Native's PanResponder.
    expect(after.x).toBe(before.x - 100);
    expect(after.y).toBe(before.y + 120);
  });

  it('a drag never ends the call, restores the view, or presses the mic', () => {
    mount();
    act(() => {
      drag(panHandlers(r), [[10, 0], [40, 40], [80, 90]]);
    });
    expect(meetingUi.get().minimized).toBe(true);
    expect(mockDc.toggleMic).not.toHaveBeenCalled();
    expect(mockDc.hangup).not.toHaveBeenCalled();
  });

  it('a tiny wobble is not a drag (so a tap still works)', () => {
    mount();
    const before = position(r);
    let claimed = true;
    act(() => {
      claimed = drag(panHandlers(r), [[2, 1], [3, -2]]).claimed;
    });
    expect(claimed).toBe(false);
    expect(position(r)).toEqual(before);
  });

  it('cannot be dragged off screen, over the status bar, or onto the bottom navigation', () => {
    mount();
    const b = bounds();
    act(() => {
      drag(panHandlers(r), [[-50, -50], [-4000, -4000]]);
    });
    expect(position(r)).toEqual({ x: b.left, y: b.top });
    act(() => {
      drag(panHandlers(r), [[50, 50], [4000, 4000]]);
    });
    const p = position(r);
    expect(p.x + 224).toBeLessThanOrEqual(b.right);
    expect(p.y + 48).toBeLessThanOrEqual(b.bottom);
    expect(p.y + 48).toBeLessThanOrEqual(screen.height - 16 - NAV_HEIGHT);
  });

  it('remembers where it was left when minimized again', () => {
    mount();
    act(() => {
      drag(panHandlers(r), [[-20, 20], [-70, 220]]);
    });
    const moved = position(r);
    act(() => r.unmount());
    mount();
    expect(position(r)).toEqual(moved);
  });

  it('a call with the other person’s video becomes a small video card', () => {
    mockDirect = { ...mockDirect, peerCamOn: true, remoteStream: {} };
    mount();
    expect(texts(r)).toContain('direct-video');
    expect(byLabel(r, 'Mute')).toBeDefined();
  });

  it('a meeting shows its title and the room view when someone is on camera', () => {
    mockDirect = { ...mockDirect, phase: 'idle' };
    mockRoom = {
      phase: 'connected',
      title: 'Standup',
      connectedAt: Date.now() - 5_000,
      micOn: true,
      participants: [{ identity: 'a', name: 'A', isLocal: false, speaking: false, micOn: true, camOn: true, videoRef: {} }],
    } as unknown as typeof room;
    mount();
    expect(texts(r)).toContain('room-video');
    act(() => byLabel(r, 'Mute').props.onPress());
    expect(mockRc.toggleMic).toHaveBeenCalledTimes(1);
    expect(mockDc.toggleMic).not.toHaveBeenCalled();
  });

  it('a meeting with nobody on camera is the pill with the meeting title', () => {
    mockDirect = { ...mockDirect, phase: 'idle' };
    mockRoom = { phase: 'connected', title: 'Standup', connectedAt: Date.now() - 5_000, micOn: true, participants: [] } as unknown as typeof room;
    mount();
    expect(texts(r)).toContain('Standup');
    expect(texts(r)).not.toContain('room-video');
  });
});

