import { describe, expect, it, vi } from "vitest";
import { AudioPresets, ScreenSharePresets, Track } from "livekit-client";
import {
  SCREEN_SHARE_ENCODING,
  avSyncOffsetMs,
  lossPct,
  readReport,
  restoreCameraSender,
  sanitizeSample,
  tuneScreenSender,
  type InboundSnapshot,
} from "./rtcTuning";
import { SCREEN_SHARE_PUBLISH_DEFAULTS, screenShareCaptureOptions } from "./rtcTuningLivekit";
import { SYSTEM_AUDIO_PUBLISH_OPTIONS } from "./screenShareAudio";
import { collectQuality, startQualitySampler, type ParticipantLike, type StatsTrackLike } from "./rtcQuality";

const report = (entries: Record<string, unknown>[]) =>
  ({ forEach: (cb: (s: Record<string, unknown>) => void) => entries.forEach(cb) }) as unknown as RTCStatsReport;

const snap = (o: Partial<InboundSnapshot>): InboundSnapshot => ({
  kind: "audio",
  packetsReceived: 0,
  packetsLost: 0,
  ...o,
});

describe("screen-share publish defaults", () => {
  it("lifts the encoder cap from the library's 15 fps to 30 fps", () => {
    expect(SCREEN_SHARE_ENCODING.maxFramerate).toBe(30);
    expect(SCREEN_SHARE_PUBLISH_DEFAULTS.screenShareEncoding).toEqual(ScreenSharePresets.h1080fps30.encoding);
  });
  // rtcTuning.ts / screenShareAudio.ts hold these as literals so the signed-in shell does not import livekit-client;
  // this is the guard that keeps the literals equal to the library presets.
  it("keeps the livekit-free literals equal to the library presets", () => {
    expect(SCREEN_SHARE_ENCODING).toEqual(ScreenSharePresets.h1080fps30.encoding);
    expect(SYSTEM_AUDIO_PUBLISH_OPTIONS.audioPreset).toEqual(AudioPresets.musicStereo);
  });
  it("keeps a fallback layer that is still 720p", () => {
    const [low] = SCREEN_SHARE_PUBLISH_DEFAULTS.screenShareSimulcastLayers!;
    expect(low!.height).toBe(720);
  });
  it("states the content hint and lets a caller add audio options", () => {
    const o = screenShareCaptureOptions({ systemAudio: "include" });
    expect(o.contentHint).toBe("detail");
    expect(o.systemAudio).toBe("include");
  });
});

describe("1:1 sender tuning", () => {
  it("sets bitrate, frame rate and maintain-resolution, and hints the track", async () => {
    const params: Record<string, unknown> = { encodings: [{}] };
    const sender = { getParameters: () => params, setParameters: vi.fn(async () => {}) } as unknown as RTCRtpSender;
    const track = {} as MediaStreamTrack & { contentHint?: string };
    Object.defineProperty(track, "contentHint", { value: "", writable: true });
    await tuneScreenSender(sender, track);
    expect((params.encodings as Record<string, number>[])[0]).toMatchObject({ maxFramerate: 30 });
    expect(params.degradationPreference).toBe("maintain-resolution");
    expect(track.contentHint).toBe("detail");
  });
  it("creates the encodings list when the browser has none yet", async () => {
    const params: Record<string, unknown> = {};
    const sender = { getParameters: () => params, setParameters: vi.fn(async () => {}) } as unknown as RTCRtpSender;
    await tuneScreenSender(sender, {} as MediaStreamTrack);
    expect((params.encodings as unknown[]).length).toBe(1);
  });
  it("a browser that rejects the parameters does not break the share", async () => {
    const sender = {
      getParameters: () => ({ encodings: [{}] }),
      setParameters: vi.fn(async () => {
        throw new Error("InvalidModificationError");
      }),
    } as unknown as RTCRtpSender;
    await expect(tuneScreenSender(sender, {} as MediaStreamTrack)).resolves.toBeUndefined();
  });
  it("the camera gets its own parameters back after a share", async () => {
    const params: Record<string, unknown> = {
      encodings: [{ maxBitrate: 5_000_000, maxFramerate: 30 }],
      degradationPreference: "maintain-resolution",
    };
    const sender = { getParameters: () => params, setParameters: vi.fn(async () => {}) } as unknown as RTCRtpSender;
    await restoreCameraSender(sender);
    expect(params.encodings).toEqual([{}]);
    expect(params.degradationPreference).toBe("balanced");
  });
});

describe("report parsing", () => {
  it("reads jitter-buffer delay, loss counters, playout timestamp and RTT", () => {
    const { inbound, rttMs } = readReport(
      report([
        {
          type: "inbound-rtp",
          kind: "audio",
          packetsReceived: 980,
          packetsLost: 20,
          jitterBufferDelay: 10,
          jitterBufferEmittedCount: 100,
          estimatedPlayoutTimestamp: 5000,
        },
        { type: "candidate-pair", nominated: true, currentRoundTripTime: 0.042 },
        { type: "codec" },
      ]),
    );
    expect(inbound).toHaveLength(1);
    expect(inbound[0]!.jitterBufferMs).toBeCloseTo(100); // 10 s / 100 samples = 100 ms
    expect(inbound[0]!.estimatedPlayoutTimestamp).toBe(5000);
    expect(rttMs).toBeCloseTo(42);
  });
  it("tolerates missing fields and a zero emitted count", () => {
    const { inbound, rttMs } = readReport(
      report([{ type: "inbound-rtp", kind: "video", jitterBufferDelay: 5, jitterBufferEmittedCount: 0 }]),
    );
    expect(inbound[0]!.jitterBufferMs).toBeUndefined();
    expect(inbound[0]!.packetsReceived).toBe(0);
    expect(rttMs).toBeUndefined();
  });
});

describe("A/V sync offset", () => {
  it("is audio minus video playout time, signed", () => {
    expect(avSyncOffsetMs(snap({ estimatedPlayoutTimestamp: 10_040 }), snap({ kind: "video", estimatedPlayoutTimestamp: 10_000 }))).toBe(40);
    expect(avSyncOffsetMs(snap({ estimatedPlayoutTimestamp: 10_000 }), snap({ kind: "video", estimatedPlayoutTimestamp: 10_090 }))).toBe(-90);
  });
  it("is unknown without an RTCP-mapped timestamp on both sides", () => {
    expect(avSyncOffsetMs(snap({}), snap({ kind: "video", estimatedPlayoutTimestamp: 1 }))).toBeUndefined();
    expect(avSyncOffsetMs(undefined, undefined)).toBeUndefined();
  });
  it("ignores a frozen receiver whose offset is seconds, not lip-sync", () => {
    expect(avSyncOffsetMs(snap({ estimatedPlayoutTimestamp: 20_000 }), snap({ kind: "video", estimatedPlayoutTimestamp: 1_000 }))).toBeUndefined();
  });
});

describe("loss over an interval", () => {
  it("uses the delta, not the whole-call total", () => {
    const prev = snap({ packetsReceived: 1000, packetsLost: 500 }); // a bad start, long past
    const cur = snap({ packetsReceived: 1990, packetsLost: 510 });
    expect(lossPct(prev, cur)).toBeCloseTo(1); // 10 lost of 1000 in this interval
  });
  it("reports nothing for too few packets or a counter reset", () => {
    expect(lossPct(undefined, snap({ packetsReceived: 5, packetsLost: 5 }))).toBeUndefined();
    expect(lossPct(snap({ packetsReceived: 900 }), snap({ packetsReceived: 100 }))).toBeUndefined();
  });
});

describe("sanitizeSample", () => {
  it("drops out-of-range and non-finite fields, keeps the rest", () => {
    expect(sanitizeSample({ avSyncMs: 9999, rttMs: 40.04, audioLossPct: NaN, audioJitterBufferMs: 80 })).toEqual({
      rttMs: 40,
      audioJitterBufferMs: 80,
    });
  });
  it("is null when nothing survives", () => {
    expect(sanitizeSample({ avSyncMs: Infinity })).toBeNull();
  });
});

function fakeTrack(entries: () => Record<string, unknown>[]): StatsTrackLike {
  return { getRTCStatsReport: async () => report(entries()) };
}

describe("collectQuality / sampler", () => {
  const mk = (aEpt: number, vEpt: number, lost: number, received: number) => {
    const audio = fakeTrack(() => [
      { type: "inbound-rtp", kind: "audio", packetsReceived: received, packetsLost: lost, jitterBufferDelay: 4, jitterBufferEmittedCount: 100, estimatedPlayoutTimestamp: aEpt },
      { type: "candidate-pair", nominated: true, currentRoundTripTime: 0.03 },
    ]);
    const video = fakeTrack(() => [
      { type: "inbound-rtp", kind: "video", packetsReceived: 500, packetsLost: 0, jitterBufferDelay: 3, jitterBufferEmittedCount: 100, estimatedPlayoutTimestamp: vEpt },
    ]);
    const p: ParticipantLike = {
      getTrackPublication: (s) =>
        s === Track.Source.Microphone ? { track: audio } : s === Track.Source.Camera ? { track: video } : undefined,
    };
    return { remoteParticipants: new Map([["p1", p]]) };
  };

  it("pairs a participant's mic with their camera and reports the offset", async () => {
    const q = await collectQuality(mk(10_060, 10_000, 0, 1000), new Map());
    expect(q).toMatchObject({ avSyncMs: 60, audioJitterBufferMs: 40, videoJitterBufferMs: 30 });
    expect(q!.rttMs).toBeCloseTo(30);
  });
  it("reports nothing for a room with nobody else in it", async () => {
    expect(await collectQuality({ remoteParticipants: new Map() }, new Map())).toBeNull();
  });
  it("a track whose stats throw does not fail the pass", async () => {
    const room = mk(1, 1, 0, 0);
    const p = room.remoteParticipants.get("p1")!;
    const bad: ParticipantLike = {
      getTrackPublication: (s) => (s === Track.Source.Microphone ? { track: { getRTCStatsReport: async () => { throw new Error("closed"); } } } : p.getTrackPublication(s)),
    };
    await expect(collectQuality({ remoteParticipants: new Map([["p1", bad]]) }, new Map())).resolves.not.toThrow();
  });
  it("samples on the interval, stops on request, and does not stack passes", async () => {
    vi.useFakeTimers();
    try {
      const send = vi.fn();
      let release!: () => void;
      const gate = new Promise<void>((r) => (release = r));
      const slow = {
        remoteParticipants: new Map([
          ["p", { getTrackPublication: () => ({ track: { getRTCStatsReport: async () => { await gate; return report([{ type: "inbound-rtp", kind: "audio", packetsReceived: 100, packetsLost: 0, jitterBufferDelay: 1, jitterBufferEmittedCount: 10 }]); } } }) } as ParticipantLike],
        ]),
      };
      const stop = startQualitySampler(slow, send, 1000);
      await vi.advanceTimersByTimeAsync(3500); // three ticks while the first is still pending
      expect(send).not.toHaveBeenCalled();
      release();
      await vi.advanceTimersByTimeAsync(10);
      expect(send).toHaveBeenCalledTimes(1);
      stop();
      await vi.advanceTimersByTimeAsync(5000);
      expect(send).toHaveBeenCalledTimes(1);
    } finally {
      vi.useRealTimers();
    }
  });
});
