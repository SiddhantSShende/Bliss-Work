/**
 * The vocabulary of the cursor-primary activity record, shared by every client
 * and mirrored by telemetry-svc (services/telemetry-svc/app/activity_model.py).
 * Keep the two in step: the server rejects what it does not recognise.
 *
 * What is NEVER part of this vocabulary: coordinates, movement paths, key
 * contents, window titles, URLs, screenshots. An interval says WHEN a person was
 * interacting, never WHAT they were doing or WHERE the pointer was.
 */

/** Every state an interval can be in. Clients report the first five; the
 *  server's reconciler alone produces UNKNOWN (see reconcile.py). DISCONNECTED
 *  is reserved: nothing produces it yet, because no source can observe it
 *  honestly (an offline client keeps observing locally and delivers later). */
export const ACTIVITY_STATES = [
  "ACTIVE",
  "IDLE",
  "AWAY",
  "MEETING",
  "FOCUS",
  "DISCONNECTED",
  "UNKNOWN",
] as const;
export type ActivityState = (typeof ACTIVITY_STATES)[number];

/** The states a client may put on the wire. */
/**
 * What a device may report. MEETING is deliberately absent: it exists in ACTIVITY_STATES because the
 * server produces it (from messaging-svc's call roster), but no client can claim it.
 */
export const CLIENT_ACTIVITY_STATES = ["ACTIVE", "IDLE", "AWAY", "FOCUS"] as const;
export type ClientActivityState = (typeof CLIENT_ACTIVITY_STATES)[number];

/**
 * Who observed an interval. Listed from most to least authoritative; the
 * reconciler resolves conflicts in exactly this order, per device.
 *
 *  - cursor_primary  the input engine in this package (the PRIMARY source)
 *  - legacy_os       the Windows foreground-app / OS-idle tracker (app.focus, os.idle)
 *  - legacy_renderer the original in-window idle accounting (the beacon counters)
 *  - server_derived  inferred by the server (e.g. a heartbeat with nothing else behind it)
 */
export const MEASUREMENT_SOURCES = [
  "cursor_primary",
  "legacy_os",
  "legacy_renderer",
  "server_derived",
] as const;
export type MeasurementSource = (typeof MEASUREMENT_SOURCES)[number];

/** The kinds of interaction the engine accepts. `os` is the OS-wide idle counter
 *  (desktop main process); the rest are in-window DOM interactions. */
export const INPUT_KINDS = ["pointer", "click", "scroll", "key", "os"] as const;
export type InputKind = (typeof INPUT_KINDS)[number];

/** What an interval rests on. Tokens, not data. */
export const ACTIVITY_EVIDENCE = [
  "pointer",
  "click",
  "scroll",
  "key",
  "os_idle",
  "lock",
  "suspend",
  "break",
  "quit",
] as const;
export type ActivityEvidence = (typeof ACTIVITY_EVIDENCE)[number];

/** Why a person is AWAY. A declared break is not idleness and must stay distinguishable. */
export const AWAY_REASONS = ["lock", "suspend", "break", "quit"] as const;
export type AwayReason = (typeof AWAY_REASONS)[number];

/** A finished stretch of one state, in epoch milliseconds. */
export interface ActivityInterval {
  /** Client-minted, stable across retries: the idempotency key. */
  id: string;
  state: ClientActivityState;
  source: MeasurementSource;
  startedAt: number;
  endedAt: number;
  /** 0..100. How strongly the evidence supports the state. Not a probability. */
  confidence: number;
  evidence: ActivityEvidence[];
  /** The task being worked on, if the person declared one. An id, never a title. */
  taskId?: string;
  /** Set exactly when state is AWAY. */
  reason?: AwayReason;
}

/**
 * Limits both sides enforce. The client keeps itself inside them; the server
 * rejects anything outside (services/telemetry-svc/app/activity_model.py).
 */
export const INTERVAL_LIMITS = {
  /** Intervals per request. */
  maxBatch: 200,
  /** One interval never spans more than this; engines roll over well before it. */
  maxDurationMs: 60 * 60_000,
  /** How far ahead of the server's clock an interval may end (after skew correction). */
  maxFutureSkewMs: 5 * 60_000,
  /** How old an interval may be and still be accepted: offline recovery window. */
  maxAgeMs: 7 * 24 * 60 * 60_000,
} as const;
