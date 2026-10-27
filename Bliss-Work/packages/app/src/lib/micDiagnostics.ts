import { TrackEvent, type LocalAudioTrack } from "livekit-client";
import { logMicProcessing } from "./callMediaErrors";

const watched = new WeakSet<LocalAudioTrack>();

/**
 * Report on a LiveKit-owned microphone now, and again every time LiveKit
 * re-acquires it (device switch, unplug, stop-on-mute) — the moments the
 * constraints are applied afresh and could have been lost.
 *
 * Idempotent per track, since LocalTrackPublished can fire again for a track
 * that is being republished, and a second listener would log every restart twice.
 *
 * This is the only mic-diagnostics function that touches `livekit-client`
 * (`TrackEvent`), so `micDiagnostics` is only loaded lazily — when a meeting
 * room is actually opened (via `useCallRoom`). The eager call path
 * (`callManager`) logs mic processing through `callMediaErrors` instead, which
 * is free of `livekit-client`.
 */
export function watchLivekitMic(track: LocalAudioTrack): void {
  if (watched.has(track)) return;
  watched.add(track);
  logMicProcessing("meeting:published", track.mediaStreamTrack);
  track.on(TrackEvent.Restarted, () => logMicProcessing("meeting:restarted", track.mediaStreamTrack));
}
