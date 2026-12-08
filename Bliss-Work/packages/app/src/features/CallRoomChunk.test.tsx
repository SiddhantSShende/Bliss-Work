import { describe, expect, it } from "vitest";

/**
 * The call room is a lazily loaded chunk (CallRoomLazy -> import("./CallRoom")). Moving livekit-client
 * behind that boundary only works if the chunk's REAL module graph still loads — no module the shell no
 * longer carries may be missing from it. Nothing here is mocked: this evaluates CallRoom, useCallRoom,
 * rtcTuningLivekit and livekit-client itself, exactly the set the dynamic import pulls in.
 *
 * It cannot join a meeting (no browser, no media, no LiveKit server in this environment) — that remains a
 * manual check, listed as UNVERIFIED in docs/performance-remediation/.
 */
describe("call-room chunk", () => {
  it("loads its real module graph through the same dynamic import the app uses", async () => {
    const mod = await import("./CallRoom");
    expect(typeof mod.CallRoom).toBe("function");
  });

  it("the lazy wrapper is importable on its own (this is all the shell carries)", async () => {
    const mod = await import("./CallRoomLazy");
    expect(Object.keys(mod).length).toBeGreaterThan(0);
  });

  it("publish defaults come from the SDK presets, evaluated from the lazily loaded module", async () => {
    const { SCREEN_SHARE_PUBLISH_DEFAULTS } = await import("../lib/rtcTuningLivekit");
    const { SCREEN_SHARE_ENCODING } = await import("../lib/rtcTuning");
    expect(SCREEN_SHARE_PUBLISH_DEFAULTS.screenShareEncoding?.maxBitrate).toBe(SCREEN_SHARE_ENCODING.maxBitrate);
    expect(SCREEN_SHARE_PUBLISH_DEFAULTS.screenShareEncoding?.maxFramerate).toBe(SCREEN_SHARE_ENCODING.maxFramerate);
  });
});
