import { EDGE_MARGIN, type Bounds, type Size } from '../meetings/floatingWindow';

/**
 * Presentation rules for the 1:1 call screen (voice and video), kept pure so they are unit-tested without a device.
 * Nothing here talks to the call: it only decides what to SHOW from the call's snapshot.
 */
export interface CallUiState {
  phase: string;
  micOn: boolean;
  camOn: boolean;
  speakerOn: boolean;
  sharing: boolean;
  reason?: string;
}

/** The one line under the name. After connection it is the running duration. */
export function callStatusText(s: Pick<CallUiState, 'phase' | 'reason'>, elapsed: string): string {
  switch (s.phase) {
    case 'outgoing':
      return 'Calling…';
    case 'connecting':
      return 'Connecting…';
    case 'reconnecting':
      return 'Reconnecting…';
    case 'connected':
      return elapsed || '00:00';
    case 'rejected':
      return 'Call declined';
    case 'failed':
      return s.reason ?? 'Call connection failed';
    case 'ended':
      return s.reason ?? 'Call ended';
    default:
      return '';
  }
}

/** The duration is only meaningful while the call is up. */
export const showsDuration = (phase: string): boolean => phase === 'connected' || phase === 'reconnecting';

export type ControlId = 'speaker' | 'camera' | 'mute' | 'flip' | 'share';

export interface ControlSpec {
  id: ControlId;
  /** Visible label under the button. */
  label: string;
  /** The control is currently "on" in the sense that it changes how the call is behaving (drawn filled). */
  active: boolean;
}

/**
 * The buttons shown for a live call, in order, with their real state taken from the session:
 *  - Mute is "active" when the microphone is OFF, so a muted call is unmistakable at a glance;
 *  - Video / Speaker are active when the camera / loudspeaker is ON;
 *  - Flip exists only while the camera is on, Share only when the device can share and the call is connected.
 * The end-call button is deliberately not in this list: it is drawn apart, larger and red.
 */
export function controlsFor(s: CallUiState, opts: { canShareScreen: boolean }): ControlSpec[] {
  const out: ControlSpec[] = [
    { id: 'speaker', label: 'Speaker', active: s.speakerOn },
    { id: 'camera', label: 'Video', active: s.camOn },
    { id: 'mute', label: s.micOn ? 'Mute' : 'Unmute', active: !s.micOn },
  ];
  if (s.camOn) out.push({ id: 'flip', label: 'Flip', active: false });
  if (opts.canShareScreen && s.phase === 'connected') out.push({ id: 'share', label: s.sharing ? 'Stop share' : 'Share', active: s.sharing });
  return out;
}

/**
 * Remote video is the full-screen picture only while it really is arriving. `peerCamOn` is what the peer says; for a
 * camera, `peerVideoFlowing` (frames actually arriving) must agree, so a camera that stopped — or a state message that
 * got lost — shows a placeholder instead of the last frame frozen on screen. A shared screen is exempt from the frame
 * test: a still screen legitimately sends very few frames.
 */
export function isVideoLayout(args: {
  peerCamOn: boolean;
  peerSharing: boolean;
  /** Defaults to true where the platform cannot report it. */
  peerVideoFlowing?: boolean;
  hasRemoteStream: boolean;
  phase: string;
}): boolean {
  const flowing = args.peerVideoFlowing ?? true;
  return (args.peerSharing || (args.peerCamOn && flowing)) && args.hasRemoteStream && (args.phase === 'connected' || args.phase === 'reconnecting');
}

/** Whether this is a video call at all (so a camera that is OFF is "camera off", not "never had one"). */
export function isVideoContext(s: { media?: string; camOn: boolean; peerCamOn: boolean; peerSharing: boolean }): boolean {
  return s.media === 'video' || s.camOn || s.peerCamOn || s.peerSharing;
}

export type SelfView = 'live' | 'off' | 'none';

/**
 * What the small self tile shows: your live camera, a camera-off placeholder (in a video call whose camera is off —
 * the tile does not vanish, so it is clear the camera is off rather than broken), or nothing (a voice call, a ring
 * you have not answered, a finished call).
 */
export function selfViewState(s: { phase: string; media?: string; camOn: boolean; hasLocalStream: boolean }): SelfView {
  const active = s.phase === 'outgoing' || s.phase === 'connecting' || s.phase === 'connected' || s.phase === 'reconnecting';
  if (!active) return 'none';
  if (s.camOn && s.hasLocalStream) return 'live';
  if (s.camOn) return 'none'; // switching on, no picture yet
  return s.media === 'video' ? 'off' : 'none';
}

/** The tile is a little wider than tall when the phone is held sideways. */
export const SELF_PREVIEW_LANDSCAPE: Size = { w: 140, h: 100 };

/** Controls hide themselves this long after the last touch while a picture is on screen. */
export const CONTROLS_HIDE_MS = 4000;

export const SELF_PREVIEW: Size = { w: 104, h: 148 };

/**
 * Where the draggable self-preview may sit: inside the screen, below the top bar and above the control panel (so it
 * can never hide a control), and clear of a side control column in landscape. `topBar` / `bottomPanel` / `sidePanel`
 * are the heights/widths those areas currently occupy — 0 for one that is hidden.
 */
export function previewBounds(
  screen: { width: number; height: number },
  insets: { top: number; bottom: number; left: number; right: number },
  occupied: { topBar: number; bottomPanel: number; sidePanel: number },
): Bounds {
  return {
    left: insets.left + EDGE_MARGIN,
    top: insets.top + occupied.topBar + EDGE_MARGIN,
    right: screen.width - insets.right - occupied.sidePanel - EDGE_MARGIN,
    bottom: screen.height - insets.bottom - occupied.bottomPanel - EDGE_MARGIN,
  };
}
