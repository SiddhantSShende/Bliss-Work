/**
 * Who belongs on the stage, when nobody has pinned anyone.
 *
 * ── Why this is not just "whoever LiveKit says is speaking" ───────────────────
 * The SFU reports speaking as a boolean that flickers: a cough, a keyboard, an
 * "mm-hm" while someone else holds the floor. Promoting on every one of those
 * turns the main tile into a strobe, and the person actually presenting keeps
 * vanishing mid-sentence. So the raw signal is filtered by TIME on both edges:
 *
 *   PROMOTE_AFTER_MS  a newcomer must hold the floor this long before taking it
 *   DEMOTE_AFTER_MS   the current speaker keeps it through pauses this long
 *
 * The asymmetry is the point. Taking the stage is made deliberately harder than
 * keeping it, so a short interjection is heard without being seen, and drawing
 * breath mid-sentence does not cost the presenter their tile.
 *
 * ── Why the stage eventually empties ─────────────────────────────────────────
 * A pause shorter than DEMOTE_AFTER_MS is a breath, not a handover, so the
 * speaker keeps the stage through it. Past that window, with nobody else
 * sustaining a challenge, the room has genuinely gone quiet — holding a
 * spotlight on someone who stopped talking a while ago is worse than
 * releasing it, so the stage clears and the view falls back to the grid.
 *
 * Pure and time-injected — no timers, no LiveKit types, no React. The caller
 * passes `now`, which is what makes every rule here testable. Note that this
 * means the DEMOTE_AFTER_MS and silence-release transitions only happen when
 * the caller actually re-invokes the reducer with a fresh `now` — a caller
 * that only re-invokes on a change of who is speaking will not see the
 * silence timeout fire on its own; see the periodic tick in CallRoom.
 */

/** How long a new voice must hold the floor before it takes the stage. */
export const PROMOTE_AFTER_MS = 500;

/** How long the current speaker may pause without losing the stage. */
export const DEMOTE_AFTER_MS = 2_000;

/**
 * What the filter remembers between samples.
 *
 * `startedAt` holds the moment each identity's CURRENT run of speech began, and
 * is deleted the moment they stop — so a run is always contiguous and a
 * stop/start cannot accumulate credit towards promotion.
 */
export interface SpeakerState {
  /** Who is on the stage, or null before anyone has spoken. */
  active: string | null;
  /** identity → when their current speaking run began. */
  startedAt: Record<string, number>;
  /** When the active speaker last fell silent; null while they are speaking. */
  silentSince: number | null;
}

export const initialSpeakerState: SpeakerState = {
  active: null,
  startedAt: {},
  silentSince: null,
};

/**
 * Fold one sample of "who is speaking right now" into the filter.
 *
 * Returns the SAME object when nothing render-relevant changed, same as
 * `pruneSpeakers` below — the periodic tick in CallRoom calls this 4×/sec for
 * the full duration of every call, so a steady state (nobody's speaking run
 * changed since the last sample) must not allocate a new object, or every
 * tick forces React to re-render the whole call surface for no reason.
 *
 * @param prev     the previous state
 * @param speaking every identity the SFU currently reports as speaking
 * @param now      caller's clock, so tests do not need timers
 */
export function reduceActiveSpeaker(
  prev: SpeakerState,
  speaking: readonly string[],
  now: number,
): SpeakerState {
  const live = new Set(speaking);

  // Start a run for anyone newly speaking; end it for anyone who stopped. A run
  // that ends is forgotten entirely — see the note on `startedAt`.
  const startedAt: Record<string, number> = {};
  for (const id of live) {
    startedAt[id] = prev.startedAt[id] ?? now;
  }

  const activeIsSpeaking = prev.active !== null && live.has(prev.active);
  const silentSince = activeIsSpeaking ? null : (prev.silentSince ?? now);

  let active: string | null;
  let finalSilentSince: number | null;

  // The floor is held: nothing else can take it while its holder is talking.
  if (activeIsSpeaking) {
    active = prev.active;
    finalSilentSince = null;
  } else {
    // The longest-running qualifying voice that is not already on stage. Longest
    // rather than first so that when two people start together the one who has
    // actually been going longer wins, instead of whichever the SFU listed first.
    let challenger: string | null = null;
    let challengerSince = Infinity;
    for (const id of live) {
      if (id === prev.active) continue;
      const since = startedAt[id]!;
      if (now - since < PROMOTE_AFTER_MS) continue;
      if (since < challengerSince) {
        challenger = id;
        challengerSince = since;
      }
    }

    if (prev.active === null) {
      // Nobody holds the stage yet — the first qualifying voice simply takes
      // it. Without one, the stage stays empty (there is nothing to release).
      active = challenger;
      finalSilentSince = challenger ? null : silentSince;
    } else if (now - silentSince! < DEMOTE_AFTER_MS) {
      // Someone does hold it, and is quiet. They keep it until the pause is
      // long enough to be a handover rather than a breath.
      active = prev.active;
      finalSilentSince = silentSince;
    } else {
      // The pause has run past the handover window. A sustained challenger
      // takes the stage; with none, the room has gone quiet and the stage
      // releases to the grid rather than holding a speaker who stopped
      // talking a while ago.
      active = challenger;
      finalSilentSince = challenger ? null : null;
    }
  }

  if (
    active === prev.active &&
    finalSilentSince === prev.silentSince &&
    sameRuns(startedAt, prev.startedAt)
  ) {
    return prev;
  }
  return { active, startedAt, silentSince: finalSilentSince };
}

/** Shallow key/value equality for `startedAt` — rebuilt fresh every sample. */
function sameRuns(a: Record<string, number>, b: Record<string, number>): boolean {
  const keys = Object.keys(a);
  if (keys.length !== Object.keys(b).length) return false;
  return keys.every((id) => a[id] === b[id]);
}

/**
 * Drop anyone who has left the room.
 *
 * The one thing that clears the stage: a tile that is not there cannot be shown,
 * and leaving it set would render an empty stage while the rest of the room
 * stays squeezed into a strip beside it.
 *
 * Returns the SAME object when nothing changed, so callers can use it as a
 * render guard.
 */
export function pruneSpeakers(prev: SpeakerState, present: ReadonlySet<string>): SpeakerState {
  const activeGone = prev.active !== null && !present.has(prev.active);
  const staleRuns = Object.keys(prev.startedAt).filter((id) => !present.has(id));
  if (!activeGone && staleRuns.length === 0) return prev;

  const startedAt = { ...prev.startedAt };
  for (const id of staleRuns) delete startedAt[id];
  return {
    active: activeGone ? null : prev.active,
    startedAt,
    silentSince: activeGone ? null : prev.silentSince,
  };
}
