import { ScreenSharePresets, type ScreenShareCaptureOptions, type TrackPublishDefaults } from "livekit-client";

/**
 * Screen-share publish/capture tuning shared by the SFU room (useCallRoom.ts)
 * and the 1:1 peer connection (callManager.ts).
 *
 * ── Why this exists ──────────────────────────────────────────────────────────
 * Neither path said anything about screen-share encoding, so both ran on library
 * or browser defaults. For the SFU room that default (livekit-client
 * `publishDefaults.screenShareEncoding`, verified in 2.23.0) is
 * `ScreenSharePresets.h1080fps15`: the capture runs at up to 30 fps but the
 * ENCODER is capped at 15. Every shared frame therefore waits up to ~66 ms for
 * the next encode slot, and scrolling, window dragging and the cursor look
 * choppy — which people report as "the share lags" even when the network is
 * fine. The fallback simulcast layer livekit derives on its own is half
 * resolution (960x540), which is not enough to read body text.
 *
 * What is NOT changed, deliberately: `degradationPreference`. livekit-client
 * already sets `maintain-resolution` for screen shares (text stays readable and
 * frame rate yields under congestion), and the codec stays VP8 — VP9/AV1 screen
 * content coding is cheaper in bandwidth but not in encoder CPU, and that trade
 * has not been measured on this fleet's hardware.
 */

/** 1080p at 30 fps. The bitrate is a CEILING, not a target: the sender's
 *  congestion control still ramps down on a constrained uplink. */
export const SCREEN_SHARE_ENCODING = ScreenSharePresets.h1080fps30.encoding;

/** One fallback layer for viewers who cannot take the full one (small tile,
 *  poor downlink): 720p keeps UI text legible where livekit's own derived
 *  layer (half of the source) does not. */
export const SCREEN_SHARE_FALLBACK_LAYERS = [ScreenSharePresets.h720fps15];

/** The room-level publish defaults for screen shares. Spread into
 *  `publishDefaults`; carries nothing for camera or microphone. */
export const SCREEN_SHARE_PUBLISH_DEFAULTS: Pick<TrackPublishDefaults, "screenShareEncoding" | "screenShareSimulcastLayers"> = {
  screenShareEncoding: SCREEN_SHARE_ENCODING,
  screenShareSimulcastLayers: SCREEN_SHARE_FALLBACK_LAYERS,
};

/**
 * Capture options for a screen share. `contentHint: "detail"` tells the encoder
 * this is UI/text, to be kept sharp — browsers infer it for getDisplayMedia, but
 * Electron's desktopCapturer path is not guaranteed to, so it is stated.
 */
export function screenShareCaptureOptions(extra?: ScreenShareCaptureOptions): ScreenShareCaptureOptions {
  return { contentHint: "detail", resolution: ScreenSharePresets.h1080fps30.resolution, ...extra };
}

/**
 * 1:1 path: apply the same intent to a bare RTCRtpSender. Without it the browser
 * picks its own bitrate ceiling and, on some builds, the degradation preference.
 * Best-effort: a browser that rejects a field must not break the share.
 */
export async function tuneScreenSender(sender: RTCRtpSender, track: MediaStreamTrack): Promise<void> {
  try {
    if ("contentHint" in track) track.contentHint = "detail";
    const params = sender.getParameters();
    if (!params.encodings?.length) params.encodings = [{}];
    const enc = params.encodings[0]!;
    enc.maxBitrate = SCREEN_SHARE_ENCODING.maxBitrate;
    enc.maxFramerate = SCREEN_SHARE_ENCODING.maxFramerate;
    (params as RTCRtpSendParameters & { degradationPreference?: string }).degradationPreference = "maintain-resolution";
    await sender.setParameters(params);
  } catch {
    // Unsupported field or a sender mid-renegotiation: the share still works on defaults.
  }
}

/** 1:1 path: the share is over and the camera takes the sender back — undo the
 *  screen-content parameters, or the camera would keep "maintain-resolution"
 *  (frame rate yielding under load) and a screen-sized bitrate ceiling. */
export async function restoreCameraSender(sender: RTCRtpSender): Promise<void> {
  try {
    const params = sender.getParameters();
    const enc = params.encodings?.[0];
    if (enc) {
      delete enc.maxBitrate;
      delete enc.maxFramerate;
    }
    (params as RTCRtpSendParameters & { degradationPreference?: string }).degradationPreference = "balanced";
    await sender.setParameters(params);
  } catch {
    // best-effort, as tuneScreenSender
  }
}

// ── Receiver statistics → quality sample ─────────────────────────────────────

/** One remote participant's inbound stats, as read from `RTCStatsReport`s. */
export interface InboundSnapshot {
  kind: "audio" | "video";
  packetsReceived: number;
  packetsLost: number;
  /** jitterBufferDelay / jitterBufferEmittedCount, in ms (average over the whole stream so far). */
  jitterBufferMs?: number;
  /** Sender-timeline playout time of the last packet, ms (needs an RTCP SR). */
  estimatedPlayoutTimestamp?: number;
  framesPerSecond?: number;
}

export interface QualitySample {
  /** Signed: positive means audio plays out AHEAD of video. */
  avSyncMs?: number;
  audioJitterBufferMs?: number;
  videoJitterBufferMs?: number;
  rttMs?: number;
  audioLossPct?: number;
  videoLossPct?: number;
}

const finite = (n: unknown): n is number => typeof n === "number" && Number.isFinite(n);

/** Read the inbound-rtp entries and the active candidate pair out of a report. */
export function readReport(report: RTCStatsReport): { inbound: InboundSnapshot[]; rttMs?: number } {
  const inbound: InboundSnapshot[] = [];
  let rttMs: number | undefined;
  report.forEach((s: Record<string, unknown>) => {
    if (s.type === "inbound-rtp" && (s.kind === "audio" || s.kind === "video")) {
      const emitted = s.jitterBufferEmittedCount;
      const delay = s.jitterBufferDelay;
      inbound.push({
        kind: s.kind,
        packetsReceived: finite(s.packetsReceived) ? s.packetsReceived : 0,
        packetsLost: finite(s.packetsLost) ? Math.max(0, s.packetsLost) : 0,
        jitterBufferMs: finite(emitted) && emitted > 0 && finite(delay) ? (delay / emitted) * 1000 : undefined,
        estimatedPlayoutTimestamp: finite(s.estimatedPlayoutTimestamp) ? s.estimatedPlayoutTimestamp : undefined,
        framesPerSecond: finite(s.framesPerSecond) ? s.framesPerSecond : undefined,
      });
    } else if (s.type === "candidate-pair" && (s.nominated === true || s.state === "succeeded") && finite(s.currentRoundTripTime)) {
      rttMs = Math.max(rttMs ?? 0, s.currentRoundTripTime * 1000);
    }
  });
  return { inbound, rttMs };
}

/**
 * Audio/video offset of ONE sync group (one participant's mic + camera, or one
 * share's audio + picture), from the two receivers' estimatedPlayoutTimestamp.
 *
 * That field is the sender-clock instant of the packet being played right now,
 * mapped through RTCP sender reports — so the difference between the audio and
 * video receivers IS the lip-sync error, taken from media timestamps rather than
 * from when the UI happened to paint. Both stats must come from the same tick;
 * the caller samples them together. Positive = audio ahead of video.
 */
export function avSyncOffsetMs(audio: InboundSnapshot | undefined, video: InboundSnapshot | undefined): number | undefined {
  const a = audio?.estimatedPlayoutTimestamp;
  const v = video?.estimatedPlayoutTimestamp;
  if (!finite(a) || !finite(v)) return undefined;
  const d = a - v;
  // A stale video receiver (frozen/paused share) yields an offset of seconds that
  // describes the freeze, not lip-sync; the server bounds it too.
  return Math.abs(d) <= 5000 ? d : undefined;
}

/** Loss fraction over the interval between two cumulative readings, as a percentage. */
export function lossPct(prev: InboundSnapshot | undefined, cur: InboundSnapshot): number | undefined {
  const received = cur.packetsReceived - (prev?.packetsReceived ?? 0);
  const lost = cur.packetsLost - (prev?.packetsLost ?? 0);
  const total = received + lost;
  if (received < 0 || lost < 0 || total < 20) return undefined; // too few packets to mean anything
  return (lost / total) * 100;
}

/** The server's accepted bounds — mirrored by messaging-svc (Go and Rust). */
export const QUALITY_LIMITS = { avSyncAbsMs: 5000, jitterBufferMs: 10000, rttMs: 30000, lossPct: 100 } as const;

/** Drop anything non-finite or out of the server's bounds, and round: a sample the
 *  server would reject whole is worse than one missing a field. */
export function sanitizeSample(s: QualitySample): QualitySample | null {
  const out: QualitySample = {};
  const put = <K extends keyof QualitySample>(k: K, v: number | undefined, lo: number, hi: number) => {
    if (finite(v) && v >= lo && v <= hi) out[k] = Math.round(v * 10) / 10;
  };
  put("avSyncMs", s.avSyncMs, -QUALITY_LIMITS.avSyncAbsMs, QUALITY_LIMITS.avSyncAbsMs);
  put("audioJitterBufferMs", s.audioJitterBufferMs, 0, QUALITY_LIMITS.jitterBufferMs);
  put("videoJitterBufferMs", s.videoJitterBufferMs, 0, QUALITY_LIMITS.jitterBufferMs);
  put("rttMs", s.rttMs, 0, QUALITY_LIMITS.rttMs);
  put("audioLossPct", s.audioLossPct, 0, QUALITY_LIMITS.lossPct);
  put("videoLossPct", s.videoLossPct, 0, QUALITY_LIMITS.lossPct);
  return Object.keys(out).length ? out : null;
}
