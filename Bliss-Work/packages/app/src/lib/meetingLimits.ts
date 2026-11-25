import type { TFunction } from "i18next";
import { ApiError } from "@taskboard/shared";

/** The server's code for a duration above the plan's limit. */
export const MEETING_DURATION_EXCEEDS_PLAN = "meeting_duration_exceeds_plan";

/** "Your current plan supports meetings up to 60 minutes." / "Meetings can be
 *  scheduled for up to 180 minutes." — the free tier's cap is the lower one. */
export function meetingLimitMessage(t: TFunction, maxMinutes: number): string {
  return maxMinutes <= 60
    ? t("meetings:limits.free", { max: maxMinutes })
    : t("meetings:limits.paid", { max: maxMinutes });
}

/** The user-facing message for a refused duration, or undefined when `err` is
 *  anything else (so the caller falls back to its own generic message). */
export function meetingLimitErrorMessage(t: TFunction, err: unknown): string | undefined {
  if (!(err instanceof ApiError) || err.domainCode !== MEETING_DURATION_EXCEEDS_PLAN) return undefined;
  const max = Number(err.details?.maxMinutes);
  return Number.isFinite(max) && max > 0 ? meetingLimitMessage(t, max) : undefined;
}
