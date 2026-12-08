// TYPE-ONLY: callManager.ts and useCall.tsx (the signed-in shell) import this module, and a value import of
// livekit-client here pulled the whole WebRTC client into every signed-in user's download. See rtcTuning.ts.
import type { ScreenShareCaptureOptions, TrackPublishOptions } from "livekit-client";

/**
 * Optional system audio for a screen share — the pieces both call paths share.
 *
 * System audio is NOT the microphone. It is a second, independent audio source
 * that rides alongside the screen video (LiveKit: Track.Source.ScreenShareAudio;
 * 1:1 calls: a second pre-negotiated audio slot), and it is only ever requested
 * when the presenter ticks "Share system audio" in the confirmation dialog.
 */

/** What the presenter chose in the dialog. */
export interface ShareStartOptions {
  /** They explicitly ticked "Share system audio". Absent/false = video only,
   *  exactly the capture this app always did. */
  audio?: boolean;
}

/**
 * `getDisplayMedia` audio constraints for shared system audio.
 *
 * Voice processing is switched OFF on purpose. Echo cancellation, noise
 * suppression and auto-gain are tuned for a person talking into a microphone;
 * applied to a video's soundtrack or music they gate it, pump it and eat the
 * quiet parts. The microphone track keeps its own processing untouched — see
 * mediaConstraints.ts, which this deliberately does not edit.
 */
export const SYSTEM_AUDIO_CONSTRAINTS: MediaTrackConstraints = {
  echoCancellation: false,
  noiseSuppression: false,
  autoGainControl: false,
};

/**
 * LiveKit capture options for a share WITH system audio.
 *
 * `selfBrowserSurface: "exclude"` removes this very tab from the picker. A
 * browser tab share with audio would otherwise be able to capture the meeting
 * tab itself — every remote participant's voice — and send it straight back to
 * them: the feedback loop. Other tabs, windows and screens stay selectable.
 */
export function systemAudioCaptureOptions(): ScreenShareCaptureOptions {
  return {
    audio: SYSTEM_AUDIO_CONSTRAINTS as ScreenShareCaptureOptions["audio"],
    selfBrowserSurface: "exclude",
    systemAudio: "include",
  };
}

/**
 * Publish options for the share's audio. The room default is a 24 kbps speech
 * preset with DTX, which turns music into a warbling mess and clips quiet
 * passages as "silence". Applies only to the screen-share audio publication
 * (the microphone is published separately and keeps the room defaults).
 */
export const SYSTEM_AUDIO_PUBLISH_OPTIONS: TrackPublishOptions = {
  // Equal to livekit's `AudioPresets.musicStereo` (asserted in rtcTuning.test.ts); a literal so this module has no livekit value import.
  audioPreset: { maxBitrate: 64_000 },
  dtx: false,
};

/**
 * How long to wait before deciding that a share's audio vanished while its
 * picture carried on.
 *
 * Closing the shared tab, or the browser's own "Stop sharing", ends the audio
 * and video tracks as two separate events, audio first. Reacting to the audio
 * the instant it ends would announce "audio stopped, your screen is still being
 * shared" a moment before the share itself ends. A short settle lets the video
 * end land first; only a picture that is STILL live afterwards means the audio
 * really was lost on its own.
 */
export const AUDIO_LOSS_SETTLE_MS = 400;

/** Why a share that asked for audio ended up without it. */
export type SystemAudioUnavailableReason = "no-track" | "peer-unsupported";

/** Does this track represent audio actually being captured right now? */
export function isLiveAudioTrack(track: MediaStreamTrack | null | undefined): track is MediaStreamTrack {
  return !!track && track.kind === "audio" && track.readyState === "live";
}

/**
 * Whether sharing a surface of this kind can pull the MEETING's own sound back
 * into the share. A tab other than this one cannot; a window or the whole
 * screen (system loopback) can, whenever the meeting is playing through the
 * speakers. Used to show an honest hint rather than a silent echo.
 */
export function mayCaptureMeetingAudio(displaySurface: string | undefined): boolean {
  return displaySurface !== "browser";
}
