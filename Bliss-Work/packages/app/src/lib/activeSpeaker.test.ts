import { describe, expect, it } from "vitest";
import {
  DEMOTE_AFTER_MS,
  PROMOTE_AFTER_MS,
  initialSpeakerState,
  pruneSpeakers,
  reduceActiveSpeaker,
  type SpeakerState,
} from "./activeSpeaker";

const A = "alice";
const B = "bob";
const C = "cara";

describe("reduceActiveSpeaker — identity stability (PERF-FE-01)", () => {
  it("returns the exact same reference when nothing changed between samples", () => {
    const t0 = 1_000;
    const seeded = reduceActiveSpeaker(initialSpeakerState, [A], t0);
    const afterPromote = reduceActiveSpeaker(seeded, [A], t0 + PROMOTE_AFTER_MS + 1);
    expect(afterPromote.active).toBe(A);

    const t1 = t0 + PROMOTE_AFTER_MS + 1 + 250;
    const next = reduceActiveSpeaker(afterPromote, [A], t1);
    expect(next).toBe(afterPromote);
  });

  it("stays stable across many repeated ticks with an unchanging speaking set", () => {
    let state = initialSpeakerState;
    state = reduceActiveSpeaker(state, [A], 0);
    state = reduceActiveSpeaker(state, [A], PROMOTE_AFTER_MS + 1);
    const settled = state;

    let now = PROMOTE_AFTER_MS + 1;
    let changes = 0;
    for (let i = 0; i < 20; i++) {
      now += 250;
      const prevState = state;
      state = reduceActiveSpeaker(state, [A], now);
      if (state !== prevState) changes++;
    }
    expect(changes).toBe(0);
    expect(state).toBe(settled);
  });

  it("stays stable across repeated ticks while nobody is speaking at all", () => {
    // The very first tick from a never-touched state legitimately records a
    // silentSince timestamp (unchanged behavior from before this fix); every
    // tick after that must be a no-op.
    let state = reduceActiveSpeaker(initialSpeakerState, [], 0);
    let now = 0;
    let changes = 0;
    for (let i = 0; i < 10; i++) {
      now += 250;
      const prevState = state;
      state = reduceActiveSpeaker(state, [], now);
      if (state !== prevState) changes++;
    }
    expect(changes).toBe(0);
  });

  it("produces a new reference the instant a new speaker takes the stage", () => {
    const empty = reduceActiveSpeaker(initialSpeakerState, [], 0);
    const seeded = reduceActiveSpeaker(empty, [A], 10);
    const promoted = reduceActiveSpeaker(seeded, [A], PROMOTE_AFTER_MS + 11);
    expect(promoted).not.toBe(seeded);
    expect(promoted.active).toBe(A);
  });

  it("produces a new reference the instant the active speaker falls silent, then stabilizes", () => {
    let state = reduceActiveSpeaker(initialSpeakerState, [A], 0);
    state = reduceActiveSpeaker(state, [A], PROMOTE_AFTER_MS + 1);
    expect(state.active).toBe(A);

    const silentAt = PROMOTE_AFTER_MS + 1 + 250;
    const wentSilent = reduceActiveSpeaker(state, [], silentAt);
    expect(wentSilent).not.toBe(state);
    expect(wentSilent.active).toBe(A); // still holds the floor through the pause
    expect(wentSilent.silentSince).toBe(silentAt);

    // Next tick, still silent, still within the demote window: identical
    // silentSince and active, so no new object.
    const nextTick = reduceActiveSpeaker(wentSilent, [], silentAt + 250);
    expect(nextTick).toBe(wentSilent);
  });

  it("releases the stage after the demote window with nobody left to challenge", () => {
    let state = reduceActiveSpeaker(initialSpeakerState, [A], 0);
    state = reduceActiveSpeaker(state, [A], PROMOTE_AFTER_MS + 1);
    const silentAt = PROMOTE_AFTER_MS + 1 + 1;
    state = reduceActiveSpeaker(state, [], silentAt);

    const demoted = reduceActiveSpeaker(state, [], silentAt + DEMOTE_AFTER_MS + 1);
    expect(demoted).not.toBe(state);
    expect(demoted.active).toBeNull();
    expect(demoted.silentSince).toBeNull();
  });

  it("hands the stage to a sustained challenger after the demote window", () => {
    const t0 = 0;
    let state = reduceActiveSpeaker(initialSpeakerState, [A], t0);
    state = reduceActiveSpeaker(state, [A], PROMOTE_AFTER_MS + 1);
    expect(state.active).toBe(A);

    // A falls silent, B starts speaking immediately and holds long enough to qualify.
    const silentAt = PROMOTE_AFTER_MS + 1;
    state = reduceActiveSpeaker(state, [B], silentAt);
    state = reduceActiveSpeaker(state, [B], silentAt + PROMOTE_AFTER_MS + 1);

    const afterDemote = reduceActiveSpeaker(state, [B], silentAt + DEMOTE_AFTER_MS + 1);
    expect(afterDemote.active).toBe(B);
  });

  it("tie-break: the longest-running qualifying challenger wins, not SFU listing order", () => {
    const t0 = 0;
    // B and C both start speaking at t0; nobody is active yet.
    let state = reduceActiveSpeaker(initialSpeakerState, [B, C], t0);
    // C stops immediately; B keeps going and crosses the promote threshold.
    state = reduceActiveSpeaker(state, [B], t0 + PROMOTE_AFTER_MS + 1);
    expect(state.active).toBe(B);
  });

  it("tie-break among two concurrent qualifying challengers picks the earlier starter", () => {
    // B starts at t0, C starts 10ms later; both cross PROMOTE_AFTER_MS at the
    // same sample. B must win (started first).
    let state = reduceActiveSpeaker(initialSpeakerState, [B], 0);
    state = reduceActiveSpeaker(state, [B, C], 10);
    state = reduceActiveSpeaker(state, [B, C], PROMOTE_AFTER_MS + 11);
    expect(state.active).toBe(B);
  });

  it("muted/not-speaking participants never qualify as a challenger", () => {
    // Nobody in `speaking` means a muted participant simply never appears in
    // the set CallRoom passes in; reduceActiveSpeaker has no visibility into
    // mute state beyond that, so stage stays empty.
    const state = reduceActiveSpeaker(initialSpeakerState, [], PROMOTE_AFTER_MS + 1);
    expect(state.active).toBeNull();
  });

  it("does not promote before the promote window has elapsed", () => {
    const state = reduceActiveSpeaker(initialSpeakerState, [A], PROMOTE_AFTER_MS - 1);
    expect(state.active).toBeNull();
  });
});

describe("reduceActiveSpeaker + pruneSpeakers interplay", () => {
  it("pruneSpeakers still bails out to the same reference after a reduceActiveSpeaker steady tick", () => {
    let state: SpeakerState = reduceActiveSpeaker(initialSpeakerState, [A], 0);
    state = reduceActiveSpeaker(state, [A], PROMOTE_AFTER_MS + 1);
    const pruned = pruneSpeakers(state, new Set([A, B]));
    expect(pruned).toBe(state);
  });
});
