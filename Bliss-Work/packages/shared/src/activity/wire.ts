/**
 * The wire contract of POST /telemetry/intervals and GET/PUT /telemetry/settings.
 * The server's pydantic models (telemetry-svc/app/activity_model.py) accept
 * exactly this shape and nothing wider.
 */
import { z } from "zod";
import {
  ACTIVITY_EVIDENCE,
  AWAY_REASONS,
  CLIENT_ACTIVITY_STATES,
  INTERVAL_LIMITS,
  type ActivityInterval,
} from "./types";

export const ACTIVITY_PLATFORMS = ["windows", "macos", "linux", "web"] as const;
export type ActivityPlatform = (typeof ACTIVITY_PLATFORMS)[number];

export const WireIntervalSchema = z.object({
  id: z.uuid(),
  state: z.enum(CLIENT_ACTIVITY_STATES),
  // Clients may only claim to be the cursor engine. Legacy and server-derived
  // intervals are written by the server itself, from the legacy beacon.
  source: z.literal("cursor_primary"),
  startedAt: z.iso.datetime({ offset: true }),
  endedAt: z.iso.datetime({ offset: true }),
  confidence: z.number().int().min(0).max(100),
  evidence: z.array(z.enum(ACTIVITY_EVIDENCE)).max(ACTIVITY_EVIDENCE.length),
  taskId: z.uuid().optional(),
  reason: z.enum(AWAY_REASONS).optional(),
});
export type WireInterval = z.infer<typeof WireIntervalSchema>;

export const IntervalBatchSchema = z.object({
  /** Stable per install (desktop) or per browser profile (web). Not hardware-derived. */
  deviceId: z.uuid(),
  /** One per delivery attempt's content; retries reuse it. */
  batchId: z.uuid(),
  /** The sender's clock when the batch was built, so the server can correct for skew. */
  clientNow: z.iso.datetime({ offset: true }),
  platform: z.enum(ACTIVITY_PLATFORMS),
  intervals: z.array(WireIntervalSchema).min(1).max(INTERVAL_LIMITS.maxBatch),
});
export type IntervalBatch = z.infer<typeof IntervalBatchSchema>;

export const IntervalAckSchema = z.object({
  accepted: z.number().int().nonnegative(),
  duplicates: z.number().int().nonnegative(),
  /** Permanently refused (never worth resending). Transient failures are non-2xx. */
  rejected: z.array(z.object({ id: z.string(), reason: z.string() })),
  /** Stored as plain ACTIVE time: the person may not attribute time to the task they named. */
  unattributed: z.array(z.string()).optional(),
  serverNow: z.string(),
});
export type IntervalAck = z.infer<typeof IntervalAckSchema>;

export const TrackingSettingsSchema = z.object({
  /** Org switch: when false, no intervals are accepted or derived for anyone in the org. */
  enabled: z.boolean(),
  idleThresholdSeconds: z.number().int().min(60).max(3600),
});
export type TrackingSettings = z.infer<typeof TrackingSettingsSchema>;

export const DEFAULT_TRACKING_SETTINGS: Readonly<TrackingSettings> = Object.freeze({
  enabled: true,
  idleThresholdSeconds: 300,
});

export function toWireInterval(iv: ActivityInterval): WireInterval {
  const wire: WireInterval = {
    id: iv.id,
    state: iv.state,
    source: "cursor_primary",
    startedAt: new Date(iv.startedAt).toISOString(),
    endedAt: new Date(iv.endedAt).toISOString(),
    confidence: Math.round(iv.confidence),
    evidence: iv.evidence,
  };
  if (iv.taskId) wire.taskId = iv.taskId;
  if (iv.reason) wire.reason = iv.reason;
  return wire;
}

/** Parse an interval that crossed a process boundary (disk, IPC). Null if malformed. */
export function parseWireInterval(raw: unknown): WireInterval | null {
  const r = WireIntervalSchema.safeParse(raw);
  if (!r.success) return null;
  const { startedAt, endedAt } = r.data;
  return Date.parse(endedAt) > Date.parse(startedAt) ? r.data : null;
}
