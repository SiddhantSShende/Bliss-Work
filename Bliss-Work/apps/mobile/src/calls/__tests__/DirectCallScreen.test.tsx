import { Dimensions, Text } from 'react-native';
import { act, create, type ReactTestInstance } from 'react-test-renderer';
import { DirectCallScreen, type DirectCallActions } from '../DirectCallScreen';
import type { CallSnapshot } from '../callController';
import { drag } from '../../test-utils/touch';

jest.mock('lucide-react-native', () => new Proxy({}, { get: () => () => null }));
jest.mock('expo-linear-gradient', () => ({ LinearGradient: () => null }));
jest.mock('react-native-safe-area-context', () => ({ useSafeAreaInsets: () => ({ top: 24, bottom: 16, left: 0, right: 0 }) }));
jest.mock('../../meetings/skin', () => ({ useMeetingSkin: () => ({ gradient: ['#111', '#222'] }) }));
jest.mock('../../components/Logo', () => ({ Logo: () => null }));
jest.mock('../../components/Avatar', () => {
  const { Text: MockText } = require('react-native');
  return { Avatar: ({ name }: { name: string }) => <MockText>{`avatar:${name}`}</MockText> };
});
const mockRtcMounts: Record<string, number> = {};
jest.mock('@livekit/react-native-webrtc', () => {
  const { View } = require('react-native');
  const { useEffect } = require('react');
  return {
    RTCView: (p: Record<string, unknown>) => {
      useEffect(() => {
        const k = String(p.streamURL);
        mockRtcMounts[k] = (mockRtcMounts[k] ?? 0) + 1;
      }, [p.streamURL]);
      return <View testID={`rtc:${String(p.streamURL)}`} {...p} />;
    },
  };
});

const stream = (url: string) => ({ toURL: () => url }) as unknown as CallSnapshot['localStream'];
const base = (over: Partial<CallSnapshot> = {}): CallSnapshot => ({
  phase: 'connected',
  micOn: true,
  camOn: false,
  camMirror: true,
  camEpoch: 0,
  speakerOn: false,
  peerCamOn: false,
  peerSharing: false,
  peerVideoFlowing: true,
  sharing: false,
  ...over,
});

const actions = (): jest.Mocked<DirectCallActions> => ({
  toggleMic: jest.fn(),
  toggleCam: jest.fn(),
  switchCamera: jest.fn(),
  toggleSpeaker: jest.fn(),
  toggleScreenShare: jest.fn(),
  hangup: jest.fn(),
  retry: jest.fn(),
  minimize: jest.fn(),
});

let r!: ReturnType<typeof create>;
function show(s: CallSnapshot, opts: { canShareScreen?: boolean; elapsed?: string; addButton?: boolean } = {}) {
  const a = actions();
  act(() => {
    r = create(
      <DirectCallScreen
        s={s}
        peer={{ name: 'Asha Rao', avatarUrl: null }}
        elapsed={opts.elapsed ?? '01:05'}
        canShareScreen={opts.canShareScreen ?? false}
        actions={a}
        addButton={opts.addButton ? <Text>ADD-MEMBER</Text> : undefined}
        hint={undefined}
      />,
    );
  });
  return a;
}
const texts = () => r.root.findAll((n) => (n.type as unknown) === 'Text').map((n) => [n.props.children].flat().filter((c) => typeof c === 'string').join(''));
const button = (label: string): ReactTestInstance | undefined => r.root.findAll((n) => n.props.accessibilityLabel === label && typeof n.props.onPress === 'function')[0];
const press = (label: string) => act(() => button(label)!.props.onPress());
const rtcUrls = () => [...new Set(r.root.findAll((n) => typeof n.props.testID === 'string' && n.props.testID.startsWith('rtc:')).map((n) => n.props.streamURL as string))];

beforeEach(() => {
  for (const k of Object.keys(mockRtcMounts)) delete mockRtcMounts[k];
  jest.spyOn(Dimensions, 'get').mockReturnValue({ width: 400, height: 800, scale: 1, fontScale: 1 });
});
afterEach(() => {
  act(() => r?.unmount());
  jest.restoreAllMocks();
});

describe('voice call', () => {
  it('centres the person, shows the name and the running time, and the standard controls', () => {
    show(base());
    const t = texts();
    expect(t).toEqual(expect.arrayContaining(['avatar:Asha Rao', 'Asha Rao', '01:05', 'Speaker', 'Video', 'Mute']));
    expect(button('End call')).toBeDefined();
    expect(rtcUrls()).toEqual([]);
  });

  it('every control calls the real call method', () => {
    const a = show(base({ camOn: true, localStream: stream('local') }), { canShareScreen: true });
    press('Mute');
    press('Speaker');
    press('Video');
    press('Flip');
    press('Share');
    expect(a.toggleMic).toHaveBeenCalledTimes(1);
    expect(a.toggleSpeaker).toHaveBeenCalledTimes(1);
    expect(a.toggleCam).toHaveBeenCalledTimes(1);
    expect(a.switchCamera).toHaveBeenCalledTimes(1);
    expect(a.toggleScreenShare).toHaveBeenCalledTimes(1);
    expect(a.hangup).not.toHaveBeenCalled();
  });

  it('shows the state of each control from the session, not from local UI state', () => {
    show(base({ micOn: false, speakerOn: true, camOn: false }));
    expect(button('Unmute')!.props.accessibilityState).toEqual({ selected: true });
    expect(button('Speaker')!.props.accessibilityState).toEqual({ selected: true });
    expect(button('Video')!.props.accessibilityState).toEqual({ selected: false });
    // a muted microphone is also flagged on the avatar
    expect(r.root.findAll((n) => n.props.accessibilityLabel === 'Your microphone is off').length).toBeGreaterThan(0);
  });

  it('a live microphone has no muted badge', () => {
    show(base());
    expect(r.root.findAll((n) => n.props.accessibilityLabel === 'Your microphone is off')).toHaveLength(0);
    expect(button('Mute')!.props.accessibilityState).toEqual({ selected: false });
  });

  it('End hangs up — and is its own, larger button, not one of the toggles', () => {
    const a = show(base());
    press('End call');
    expect(a.hangup).toHaveBeenCalledTimes(1);
    const end = r.root.findAll((n) => n.props.accessibilityLabel === 'End call' && typeof n.props.onPress === 'function')[0]!;
    const style = typeof end.props.style === 'function' ? end.props.style({ pressed: false }) : end.props.style;
    expect(JSON.stringify(style)).toMatch(/68/);
  });

  it('can be minimized while connected, and offers nothing to minimize before the call is up', () => {
    const a = show(base());
    press('Minimize call');
    expect(a.minimize).toHaveBeenCalledTimes(1);
    act(() => r.unmount());
    show(base({ phase: 'outgoing' }));
    expect(button('Minimize call')).toBeUndefined();
  });

  it('outgoing and connecting calls say so and show no duration', () => {
    show(base({ phase: 'outgoing' }));
    expect(texts()).toContain('Calling…');
    expect(texts()).not.toContain('01:05');
    act(() => r.unmount());
    show(base({ phase: 'connecting' }));
    expect(texts()).toContain('Connecting…');
  });

  it('shows Reconnecting while keeping the call controls', () => {
    show(base({ phase: 'reconnecting' }));
    expect(texts()).toContain('Reconnecting…');
    expect(button('Mute')).toBeDefined();
  });

  it('offers screen share only when the device can share', () => {
    show(base(), { canShareScreen: false });
    expect(button('Share')).toBeUndefined();
    act(() => r.unmount());
    show(base(), { canShareScreen: true });
    expect(button('Share')).toBeDefined();
  });

  it('warns while you are sharing your screen', () => {
    show(base({ sharing: true }), { canShareScreen: true });
    expect(texts()).toContain('You are sharing your screen');
    expect(button('Stop share')).toBeDefined();
  });

  it('shows the add-member button on a live call, and not while it is still being set up', () => {
    show(base(), { addButton: true });
    expect(texts()).toContain('ADD-MEMBER');
    act(() => r.unmount());
    show(base({ phase: 'outgoing' }), { addButton: true });
    expect(texts()).not.toContain('ADD-MEMBER');
  });
});

describe('finished calls', () => {
  it('a failed call offers Retry and End call, with the real reason', () => {
    const a = show(base({ phase: 'failed', reason: 'Network lost' }));
    expect(texts()).toContain('Network lost');
    press('Retry');
    expect(a.retry).toHaveBeenCalledTimes(1);
    press('End call');
    expect(a.hangup).toHaveBeenCalledTimes(1);
    expect(button('Mute')).toBeUndefined();
  });

  it('a declined or ended call offers Close', () => {
    const a = show(base({ phase: 'rejected' }));
    expect(texts()).toContain('Call declined');
    press('Close');
    expect(a.hangup).toHaveBeenCalledTimes(1);
  });
});

describe('video call', () => {
  const video = (over: Partial<CallSnapshot> = {}) =>
    base({ peerCamOn: true, remoteStream: stream('remote'), camOn: true, localStream: stream('local'), ...over });

  it('shows the other person full-screen and your own camera as a small card', () => {
    show(video());
    expect(rtcUrls()).toEqual(expect.arrayContaining(['remote', 'local']));
    // subtle overlay: name + duration, no big centred avatar
    expect(texts()).toEqual(expect.arrayContaining(['Asha Rao', '01:05']));
    expect(texts().some((t) => t.startsWith('avatar:'))).toBe(false);
  });

  it('puts Flip camera in the top bar, once — not also in the control panel', () => {
    show(video());
    const flips = r.root.findAll((n) => n.props.accessibilityLabel === 'Flip camera' || n.props.accessibilityLabel === 'Flip').filter((n) => typeof n.props.onPress === 'function');
    expect(flips).toHaveLength(1);
    expect(flips[0]!.props.accessibilityLabel).toBe('Flip camera');
  });

  it('when their camera is off the call carries on with their photo and a Camera off tag, and your own preview stays', () => {
    show(video({ peerCamOn: false }));
    expect(texts()).toEqual(expect.arrayContaining(['avatar:Asha Rao', 'Camera off', '01:05']));
    expect(rtcUrls()).toContain('local');
    expect(button('Mute')).toBeDefined(); // controls, audio and duration untouched
  });

  it('a shared screen is fitted whole, not cropped', () => {
    show(video({ peerCamOn: false, peerSharing: true }));
    const remote = r.root.findAll((n) => n.props.testID === 'rtc:remote')[0]!;
    expect(remote.props.objectFit).toBe('contain');
    expect(texts()).toContain('Asha Rao is sharing their screen');
  });

  it('a tap on the picture hides the overlays, and another shows them again', () => {
    show(video());
    expect(button('Mute')).toBeDefined();
    const tapTarget = () => r.root.findAll((n) => n.props.accessible === false && typeof n.props.onPress === 'function')[0]!;
    act(() => tapTarget().props.onPress());
    expect(button('Mute')).toBeUndefined();
    expect(button('End call')).toBeUndefined();
    act(() => tapTarget().props.onPress());
    expect(button('End call')).toBeDefined();
  });

  it('a finished video call always shows its buttons, even if the overlays were hidden', () => {
    show(video());
    const tapTarget = () => r.root.findAll((n) => n.props.accessible === false && typeof n.props.onPress === 'function')[0]!;
    act(() => tapTarget().props.onPress());
    act(() => r.update(
      <DirectCallScreen s={base({ phase: 'ended' })} peer={{ name: 'Asha Rao' }} elapsed="" canShareScreen={false} actions={actions()} />,
    ));
    expect(button('Close')).toBeDefined();
  });

  describe('the draggable self-preview', () => {
    const previewHandlers = () => r.root.findAll((n) => n.props.accessibilityLabel === 'Your camera. Tap to enlarge, drag to move.' && typeof n.props.onMoveShouldSetResponder === 'function')[0]!.props;
    const previewPos = () => {
      const host = r.root.findAll((n) => n.props.accessibilityLabel === 'Your camera. Tap to enlarge, drag to move.' && typeof n.props.onMoveShouldSetResponder === 'function')[0]!;
      const flat = (Array.isArray(host.props.style) ? host.props.style.flat(3) : [host.props.style]) as { left?: any; top?: any }[];
      const read = (v: any) => (typeof v === 'number' ? v : v.__getValue());
      return { x: read(flat.find((s) => s?.left !== undefined)!.left), y: read(flat.find((s) => s?.top !== undefined)!.top) };
    };

    it('starts in the top-right corner, below the top bar', () => {
      show(video());
      const p = previewPos();
      expect(p.x + 104).toBeGreaterThan(400 - 24);
      expect(p.y).toBeGreaterThanOrEqual(24 + 56);
    });

    it('follows the finger', () => {
      show(video());
      const before = previewPos();
      act(() => {
        drag(previewHandlers(), [[-20, 20], [-120, 220]]);
      });
      const after = previewPos();
      expect(after.x).toBe(before.x - 100);
      expect(after.y).toBe(before.y + 200);
    });

    it('can never be dragged over the controls, under the status bar, or off screen', () => {
      show(video());
      act(() => {
        drag(previewHandlers(), [[40, 40], [4000, 4000]]);
      });
      const down = previewPos();
      // the control panel (padding + row + gap + end button + padding) plus the bottom inset stay clear
      expect(down.y + 148).toBeLessThanOrEqual(800 - 16 - (16 + 56 + 22 + 16 + 68 + 16));
      expect(down.x + 104).toBeLessThanOrEqual(400);
      act(() => {
        drag(previewHandlers(), [[-40, -40], [-4000, -4000]]);
      });
      const up = previewPos();
      expect(up.x).toBeGreaterThanOrEqual(0);
      expect(up.y).toBeGreaterThanOrEqual(24 + 56);
    });

    it('may use the space the controls leave when they are hidden', () => {
      show(video());
      act(() => {
        drag(previewHandlers(), [[40, 40], [4000, 4000]]);
      });
      const withControls = previewPos();
      const tapTarget = r.root.findAll((n) => n.props.accessible === false && typeof n.props.onPress === 'function')[0]!;
      act(() => tapTarget.props.onPress());
      // hiding the overlays widens the area it may use; dragging again can now go lower than before
      act(() => {
        drag(previewHandlers(), [[40, 40], [4000, 4000]]);
      });
      expect(previewPos().y).toBeGreaterThan(withControls.y);
    });
  });
});

describe('a phone held sideways', () => {
  it('shows one compact row of icon-only controls (still labelled for TalkBack) with End kept apart in red', () => {
    jest.spyOn(Dimensions, 'get').mockReturnValue({ width: 800, height: 360, scale: 1, fontScale: 1 });
    show(base());
    expect(texts()).not.toContain('Speaker');
    for (const label of ['Speaker', 'Video', 'Mute', 'End call']) expect(button(label)).toBeDefined();
  });
});

// ── camera off / on, in both directions ────────────────────────────────────────────────────────────────────
const live = (over: Partial<CallSnapshot> = {}) => base({ media: 'video', peerCamOn: true, remoteStream: stream('remote'), camOn: true, localStream: stream('local'), ...over });
const zOrders = (url: string) => [...new Set(r.root.findAll((n) => n.props.testID === `rtc:${url}`).map((n) => n.props.zOrder ?? 0))];
const rerender = (s: CallSnapshot) =>
  act(() => r.update(<DirectCallScreen s={s} peer={{ name: 'Asha Rao', avatarUrl: null }} elapsed="01:05" canShareScreen={false} actions={actions()} />));

describe('the other person turns their camera off and on', () => {
  it('shows their photo and a Camera off tag instead of a frozen picture, and keeps duration, mic and controls', () => {
    show(live());
    expect(texts()).not.toContain('Camera off');
    rerender(live({ peerCamOn: false }));
    expect(texts()).toEqual(expect.arrayContaining(['avatar:Asha Rao', 'Camera off', '01:05']));
    expect(button('Mute')).toBeDefined();
    expect(button('End call')).toBeDefined();
  });

  it('keeps the SAME remote renderer mounted through off and on — it is covered, never torn down and rebuilt', () => {
    show(live());
    rerender(live({ peerCamOn: false }));
    rerender(live({ peerCamOn: true }));
    rerender(live({ peerCamOn: false }));
    rerender(live({ peerCamOn: true }));
    expect(mockRtcMounts.remote).toBe(1);
    expect(texts()).not.toContain('Camera off');
  });

  it('their live picture comes back by itself when the camera is turned back on', () => {
    show(live({ peerCamOn: false }));
    expect(texts()).toContain('avatar:Asha Rao');
    rerender(live({ peerCamOn: true }));
    expect(texts().some((t) => t.startsWith('avatar:'))).toBe(false);
    expect(texts()).toContain('Asha Rao'); // the name overlay of the video layout
  });

  it('does not leave the last frame up when their frames stop arriving, even if no camera-off message came', () => {
    show(live({ peerVideoFlowing: false }));
    expect(texts()).toEqual(expect.arrayContaining(['avatar:Asha Rao', 'Camera off']));
    rerender(live({ peerVideoFlowing: true }));
    expect(texts().some((t) => t.startsWith('avatar:'))).toBe(false);
  });

  it('a shared screen stays up even when it sends few frames', () => {
    show(live({ peerCamOn: false, peerSharing: true, peerVideoFlowing: false }));
    expect(texts()).toContain('Asha Rao is sharing their screen');
    expect(texts()).not.toContain('Camera off');
  });

  it('your own live picture is untouched by their camera going off', () => {
    show(live());
    rerender(live({ peerCamOn: false }));
    expect(zOrders('local')).toEqual([1]);
    expect(mockRtcMounts.local).toBe(1);
  });

  it('a plain voice call does not claim anyone\'s camera is off', () => {
    show(base({ media: 'audio' }));
    expect(texts()).not.toContain('Camera off');
  });
});

describe('you turn your own camera off and on', () => {
  it('keeps a Camera off tile (it does not vanish) while their video stays live', () => {
    show(live());
    rerender(live({ camOn: false, localStream: undefined }));
    expect(texts()).toContain('Camera off');
    expect(r.root.findAll((n) => n.props.accessibilityLabel === 'Your camera is off. Drag to move.').length).toBeGreaterThan(0);
    expect(rtcUrls()).toContain('remote');
    expect(button('Video')!.props.accessibilityState).toEqual({ selected: false });
  });

  it('nothing happens when the camera-off tile is tapped (it does not enlarge an empty picture)', () => {
    show(live({ camOn: false, localStream: undefined }));
    const tile = r.root.findAll((n) => n.props.accessibilityLabel === 'Your camera is off. Drag to move.' && typeof n.props.onPress === 'function');
    expect(tile).toHaveLength(0); // not a button at all
    expect(texts()).not.toContain('You');
  });

  it('your live picture returns when the camera is turned back on', () => {
    show(live({ camOn: false, localStream: undefined }));
    rerender(live());
    expect(rtcUrls()).toContain('local');
    expect(button('Video')!.props.accessibilityState).toEqual({ selected: true });
  });

  it('a voice call has no camera tile at all', () => {
    show(base({ media: 'audio' }));
    expect(r.root.findAll((n) => typeof n.props.accessibilityLabel === 'string' && n.props.accessibilityLabel.startsWith('Your camera')).length).toBe(0);
  });
});

describe('an outgoing video call', () => {
  it('shows your own camera while it is still ringing', () => {
    show(base({ phase: 'outgoing', media: 'video', camOn: true, localStream: stream('local') }));
    expect(texts()).toContain('Calling…');
    expect(rtcUrls()).toEqual(['local']);
  });

  it('shows no tile before the camera has a picture', () => {
    show(base({ phase: 'outgoing', media: 'video', camOn: true }));
    expect(rtcUrls()).toEqual([]);
  });
});

describe('enlarging your own view', () => {
  const tileLabel = 'Your camera. Tap to enlarge, drag to move.';
  const tap = (label: string) => act(() => r.root.findAll((n) => n.props.accessibilityLabel === label && typeof n.props.onPress === 'function')[0]!.props.onPress());

  it('tapping your preview makes your camera the big picture and moves them into the small tile', () => {
    show(live());
    expect(zOrders('remote')).toEqual([0]);
    expect(zOrders('local')).toEqual([1]);
    tap(tileLabel);
    expect(zOrders('local')).toEqual([0]); // full screen, not a tile
    expect(zOrders('remote')).toEqual([1]); // now the small tile
    expect(texts()).toContain('You');
  });

  it('the small tile says how to go back, and tapping it restores the normal layout', () => {
    show(live());
    tap(tileLabel);
    const back = 'Asha Rao. Tap to return to the normal view, drag to move.';
    expect(r.root.findAll((n) => n.props.accessibilityLabel === back).length).toBeGreaterThan(0);
    tap(back);
    expect(zOrders('remote')).toEqual([0]);
    expect(zOrders('local')).toEqual([1]);
    expect(texts()).not.toContain('You');
  });

  it('their video keeps running in the tile while you are enlarged, and a camera-off shows their photo there', () => {
    show(live());
    tap(tileLabel);
    expect(rtcUrls()).toEqual(expect.arrayContaining(['remote', 'local']));
    rerender(live({ peerCamOn: false }));
    expect(texts()).toContain('avatar:Asha Rao');
    expect(button('Mute')).toBeDefined();
  });

  it('turning your camera off while enlarged goes back to the normal layout instead of stranding the screen', () => {
    show(live());
    tap(tileLabel);
    rerender(live({ camOn: false, localStream: undefined }));
    expect(texts()).not.toContain('You');
    expect(rtcUrls()).toContain('remote');
  });

  it('call controls, the minimize button and the end button all stay available while enlarged', () => {
    show(live());
    tap(tileLabel);
    for (const label of ['Mute', 'Speaker', 'Video', 'End call', 'Minimize call', 'Flip camera']) expect(button(label)).toBeDefined();
  });
});

describe('controls hide on their own and come back on a touch', () => {
  beforeEach(() => jest.useFakeTimers());
  afterEach(() => jest.useRealTimers());
  const tapPicture = () => act(() => r.root.findAll((n) => n.props.accessible === false && typeof n.props.onPress === 'function')[0]!.props.onPress());
  const advance = (ms: number) => act(() => void jest.advanceTimersByTime(ms));

  it('hide a few seconds after the last touch over a video, and a tap brings them back', () => {
    show(live());
    expect(button('End call')).toBeDefined();
    advance(3900);
    expect(button('End call')).toBeDefined();
    advance(200);
    expect(button('End call')).toBeUndefined();
    tapPicture();
    expect(button('End call')).toBeDefined();
  });

  it('a button press counts as a touch: it restarts the countdown and does not toggle the screen', () => {
    const a = show(live());
    advance(3000);
    press('Mute');
    expect(a.toggleMic).toHaveBeenCalledTimes(1);
    expect(button('End call')).toBeDefined(); // pressing a button did not hide anything
    advance(3000);
    expect(button('End call')).toBeDefined(); // 3s since the press, not 6s since the start
    advance(1100);
    expect(button('End call')).toBeUndefined();
  });

  it('a tap on empty video hides them at once, and the countdown never hides them while they are being re-shown', () => {
    show(live());
    tapPicture();
    expect(button('End call')).toBeUndefined();
    tapPicture();
    expect(button('End call')).toBeDefined();
    advance(3000);
    expect(button('End call')).toBeDefined();
  });

  it('never hide in a voice layout, or on a finished call', () => {
    show(base({ media: 'audio' }));
    advance(20_000);
    expect(button('End call')).toBeDefined();
    act(() => r.unmount());
    show(live({ phase: 'ended' }));
    advance(20_000);
    expect(button('Close')).toBeDefined();
  });

  it('never hide while a screen reader is on', async () => {
    const { AccessibilityInfo } = require('react-native');
    jest.spyOn(AccessibilityInfo, 'isScreenReaderEnabled').mockResolvedValue(true);
    show(live());
    await act(async () => {
      await Promise.resolve();
    });
    advance(20_000);
    expect(button('End call')).toBeDefined();
  });
});
