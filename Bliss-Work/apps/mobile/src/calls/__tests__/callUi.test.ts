import { callStatusText, controlsFor, isVideoContext, isVideoLayout, previewBounds, SELF_PREVIEW, selfViewState, showsDuration, type CallUiState } from '../callUi';
import { clampPosition } from '../../meetings/floatingWindow';

const live: CallUiState = { phase: 'connected', micOn: true, camOn: false, speakerOn: false, sharing: false };

describe('callStatusText', () => {
  it('names each stage of the call', () => {
    expect(callStatusText({ phase: 'outgoing' }, '')).toBe('Calling…');
    expect(callStatusText({ phase: 'connecting' }, '')).toBe('Connecting…');
    expect(callStatusText({ phase: 'reconnecting' }, '03:10')).toBe('Reconnecting…');
    expect(callStatusText({ phase: 'rejected' }, '')).toBe('Call declined');
  });

  it('shows the running duration once connected (00:00 before the first tick)', () => {
    expect(callStatusText({ phase: 'connected' }, '01:05')).toBe('01:05');
    expect(callStatusText({ phase: 'connected' }, '')).toBe('00:00');
  });

  it('uses the real reason when a call fails or ends, with a fallback', () => {
    expect(callStatusText({ phase: 'failed', reason: 'Network lost' }, '')).toBe('Network lost');
    expect(callStatusText({ phase: 'failed' }, '')).toBe('Call connection failed');
    expect(callStatusText({ phase: 'ended', reason: 'Call ended by Asha' }, '')).toBe('Call ended by Asha');
    expect(callStatusText({ phase: 'ended' }, '')).toBe('Call ended');
  });
});

describe('showsDuration', () => {
  it('is true only while the call is up', () => {
    expect(showsDuration('connected')).toBe(true);
    expect(showsDuration('reconnecting')).toBe(true);
    for (const p of ['outgoing', 'connecting', 'incoming', 'ended', 'failed', 'rejected', 'idle']) expect(showsDuration(p)).toBe(false);
  });
});

describe('controlsFor', () => {
  const ids = (s: CallUiState, canShare = false) => controlsFor(s, { canShareScreen: canShare }).map((c) => c.id);
  const get = (s: CallUiState, id: string, canShare = false) => controlsFor(s, { canShareScreen: canShare }).find((c) => c.id === id);

  it('offers speaker, video and mute for a plain voice call, in that order', () => {
    expect(ids(live)).toEqual(['speaker', 'camera', 'mute']);
  });

  it('draws a muted call as active "Unmute" so it cannot be missed, and a live mic as inactive "Mute"', () => {
    expect(get({ ...live, micOn: false }, 'mute')).toEqual({ id: 'mute', label: 'Unmute', active: true });
    expect(get(live, 'mute')).toEqual({ id: 'mute', label: 'Mute', active: false });
  });

  it('shows the real camera and speaker state', () => {
    expect(get({ ...live, camOn: true }, 'camera')!.active).toBe(true);
    expect(get(live, 'camera')!.active).toBe(false);
    expect(get({ ...live, speakerOn: true }, 'speaker')!.active).toBe(true);
    expect(get(live, 'speaker')!.active).toBe(false);
  });

  it('offers Flip only while the camera is on', () => {
    expect(ids(live)).not.toContain('flip');
    expect(ids({ ...live, camOn: true })).toContain('flip');
  });

  it('offers screen share only when the device can and the call is connected', () => {
    expect(ids(live, true)).toContain('share');
    expect(ids(live, false)).not.toContain('share');
    expect(ids({ ...live, phase: 'reconnecting' }, true)).not.toContain('share');
    expect(get({ ...live, sharing: true }, 'share', true)).toEqual({ id: 'share', label: 'Stop share', active: true });
    expect(get(live, 'share', true)).toEqual({ id: 'share', label: 'Share', active: false });
  });

  it('never puts End in the list — it is drawn apart, larger and red', () => {
    expect(ids({ ...live, camOn: true }, true).join()).not.toMatch(/end|hang/);
  });
});

describe('isVideoLayout', () => {
  const base = { peerCamOn: true, peerSharing: false, hasRemoteStream: true, phase: 'connected' };
  it('is full-screen remote video only while video really arrives on a live call', () => {
    expect(isVideoLayout(base)).toBe(true);
    expect(isVideoLayout({ ...base, peerCamOn: false, peerSharing: true })).toBe(true);
    expect(isVideoLayout({ ...base, peerCamOn: false })).toBe(false); // their camera is off: a clean voice layout
    expect(isVideoLayout({ ...base, hasRemoteStream: false })).toBe(false);
    expect(isVideoLayout({ ...base, phase: 'outgoing' })).toBe(false);
    expect(isVideoLayout({ ...base, phase: 'ended' })).toBe(false);
  });

  it('never shows a camera whose frames have stopped, even if the peer still says it is on (no frozen last frame)', () => {
    expect(isVideoLayout({ ...base, peerVideoFlowing: false })).toBe(false);
    expect(isVideoLayout({ ...base, peerVideoFlowing: true })).toBe(true);
    // where the platform cannot report frame flow the peer's own flag decides, as before
    expect(isVideoLayout({ ...base, peerVideoFlowing: undefined })).toBe(true);
  });

  it('keeps a shared screen on even when few frames arrive (a still screen sends almost none)', () => {
    expect(isVideoLayout({ ...base, peerCamOn: false, peerSharing: true, peerVideoFlowing: false })).toBe(true);
  });

  it('resumes the picture when frames flow again', () => {
    expect(isVideoLayout({ ...base, peerVideoFlowing: false })).toBe(false);
    expect(isVideoLayout({ ...base, peerVideoFlowing: true })).toBe(true);
  });
});

describe('isVideoContext', () => {
  it('is a video call when it was placed as one, or either camera is or was on', () => {
    expect(isVideoContext({ media: 'video', camOn: false, peerCamOn: false, peerSharing: false })).toBe(true);
    expect(isVideoContext({ media: 'audio', camOn: true, peerCamOn: false, peerSharing: false })).toBe(true);
    expect(isVideoContext({ media: 'audio', camOn: false, peerCamOn: true, peerSharing: false })).toBe(true);
    expect(isVideoContext({ media: 'audio', camOn: false, peerCamOn: false, peerSharing: true })).toBe(true);
    expect(isVideoContext({ media: 'audio', camOn: false, peerCamOn: false, peerSharing: false })).toBe(false);
  });
});

describe('selfViewState', () => {
  const v = (over: Partial<Parameters<typeof selfViewState>[0]> = {}) => selfViewState({ phase: 'connected', media: 'video', camOn: true, hasLocalStream: true, ...over });
  it('shows your live camera as soon as it has a picture — including while the call rings or connects', () => {
    for (const phase of ['outgoing', 'connecting', 'connected', 'reconnecting']) expect(v({ phase })).toBe('live');
  });
  it('shows a camera-off placeholder (not nothing) in a video call whose camera is off', () => {
    expect(v({ camOn: false, hasLocalStream: false })).toBe('off');
    expect(v({ camOn: false, hasLocalStream: true })).toBe('off');
  });
  it('shows nothing for a voice call, a camera still starting, or a call that is not up', () => {
    expect(v({ media: 'audio', camOn: false, hasLocalStream: false })).toBe('none');
    expect(v({ camOn: true, hasLocalStream: false })).toBe('none');
    for (const phase of ['incoming', 'ended', 'failed', 'rejected', 'idle']) expect(v({ phase })).toBe('none');
  });
});

describe('previewBounds', () => {
  const screen = { width: 400, height: 800 };
  const insets = { top: 30, bottom: 20, left: 0, right: 0 };

  it('keeps the self-preview below the top bar and above the control panel, so it can never cover a control', () => {
    const b = previewBounds(screen, insets, { topBar: 56, bottomPanel: 194, sidePanel: 0 });
    const lowest = clampPosition({ x: 0, y: 9999 }, SELF_PREVIEW, b);
    expect(lowest.y + SELF_PREVIEW.h).toBeLessThanOrEqual(800 - 20 - 194);
    const highest = clampPosition({ x: 0, y: -9999 }, SELF_PREVIEW, b);
    expect(highest.y).toBeGreaterThanOrEqual(30 + 56);
  });

  it('keeps it inside the side edges', () => {
    const b = previewBounds(screen, { ...insets, left: 40, right: 40 }, { topBar: 56, bottomPanel: 194, sidePanel: 0 });
    expect(clampPosition({ x: -999, y: 100 }, SELF_PREVIEW, b).x).toBeGreaterThanOrEqual(40);
    expect(clampPosition({ x: 9999, y: 100 }, SELF_PREVIEW, b).x + SELF_PREVIEW.w).toBeLessThanOrEqual(400 - 40);
  });

  it('gives the whole picture back when the overlays are hidden', () => {
    const shown = previewBounds(screen, insets, { topBar: 56, bottomPanel: 194, sidePanel: 0 });
    const hidden = previewBounds(screen, insets, { topBar: 0, bottomPanel: 0, sidePanel: 0 });
    expect(hidden.bottom).toBeGreaterThan(shown.bottom);
    expect(hidden.top).toBeLessThan(shown.top);
  });
});
