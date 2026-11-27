import { Track } from "livekit-client";
import {
  avSyncOffsetMs,
  lossPct,
  readReport,
  sanitizeSample,
  type InboundSnapshot,
  type QualitySample,
} from "./rtcTuning";

/**
 * Samples what this client is actually RECEIVING from the SFU — audio/video
 * sync, jitter-buffer depth, loss, RTT — and reports it as bounded numbers.
 *
 * Deliberately not React state: these change every tick for every participant,
 * and nothing on screen depends on them. A timer reads `RTCStatsReport`s, and
 * the only output is a fire-and-forget POST (see callTelemetryMediaQuality).
 *
 * The structural types below (rather than livekit's classes) are what let the
 * tests drive it with plain objects.
 */

export interface StatsTrackLike {
  getRTCStatsReport?: () => Promise<RTCStatsReport | undefined>;
}
interface PublicationLike {
  track?: StatsTrackLike | null;
}
export interface ParticipantLike {
  getTrackPublication(source: Track.Source): PublicationLike | undefined;
}
export interface RoomLike {
  remoteParticipants: Map<string, ParticipantLike>;
}

export const QUALITY_INTERVAL_MS = 15_000;

/** A sync group is the audio and picture the BROWSER lip-syncs together:
 *  livekit-server puts camera+mic in one stream and screen+share-audio in
 *  another (rtc.StreamFromTrackSource), so those are the pairs to compare. */
const GROUPS: ReadonlyArray<{ audio: Track.Source; video: Track.Source }> = [
  { audio: Track.Source.Microphone, video: Track.Source.Camera },
  { audio: Track.Source.ScreenShareAudio, video: Track.Source.ScreenShare },
];

async function snapshot(track: StatsTrackLike | null | undefined): Promise<{ snap?: InboundSnapshot; rttMs?: number }> {
  try {
    const report = await track?.getRTCStatsReport?.();
    if (!report) return {};
    const { inbound, rttMs } = readReport(report);
    // A per-track receiver report holds one inbound-rtp.
    return { snap: inbound[0], rttMs };
  } catch {
    return {};
  }
}

/**
 * One measurement pass. `prev` carries the previous cumulative packet counts per
 * track so loss is for THIS interval, not the whole call; it is mutated.
 */
export async function collectQuality(
  room: RoomLike,
  prev: Map<StatsTrackLike, InboundSnapshot>,
): Promise<QualitySample | null> {
  const sample: QualitySample = {};
  const worse = (cur: number | undefined, next: number | undefined) =>
    next === undefined ? cur : cur === undefined ? next : Math.max(cur, next);

  for (const p of room.remoteParticipants.values()) {
    for (const g of GROUPS) {
      const aTrack = p.getTrackPublication(g.audio)?.track;
      const vTrack = p.getTrackPublication(g.video)?.track;
      const [a, v] = await Promise.all([snapshot(aTrack), snapshot(vTrack)]);

      const offset = avSyncOffsetMs(a.snap, v.snap);
      if (offset !== undefined && (sample.avSyncMs === undefined || Math.abs(offset) > Math.abs(sample.avSyncMs))) {
        sample.avSyncMs = offset;
      }
      if (a.snap && aTrack) {
        sample.audioJitterBufferMs = worse(sample.audioJitterBufferMs, a.snap.jitterBufferMs);
        sample.audioLossPct = worse(sample.audioLossPct, lossPct(prev.get(aTrack), a.snap));
        prev.set(aTrack, a.snap);
      }
      if (v.snap && vTrack) {
        sample.videoJitterBufferMs = worse(sample.videoJitterBufferMs, v.snap.jitterBufferMs);
        sample.videoLossPct = worse(sample.videoLossPct, lossPct(prev.get(vTrack), v.snap));
        prev.set(vTrack, v.snap);
      }
      sample.rttMs = worse(sample.rttMs, worse(a.rttMs, v.rttMs));
    }
  }
  return sanitizeSample(sample);
}

/** Start sampling `room`; returns the stop function. Never throws, never reports
 *  an empty sample (a room with nobody else in it has nothing to measure). */
export function startQualitySampler(
  room: RoomLike,
  send: (sample: QualitySample) => void,
  intervalMs = QUALITY_INTERVAL_MS,
): () => void {
  const prev = new Map<StatsTrackLike, InboundSnapshot>();
  let stopped = false;
  let running = false; // a slow getStats must not stack passes on top of each other
  const tick = async () => {
    if (stopped || running) return;
    running = true;
    try {
      const sample = await collectQuality(room, prev);
      if (sample && !stopped) send(sample);
    } catch {
      // telemetry must never affect the call
    } finally {
      running = false;
    }
  };
  const timer = setInterval(() => void tick(), intervalMs);
  return () => {
    stopped = true;
    clearInterval(timer);
    prev.clear();
  };
}
