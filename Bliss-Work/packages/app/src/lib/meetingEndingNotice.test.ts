/**
 * The "10 minutes left" toast: shown once per (call, end time), top-right, gone
 * within 5 seconds, never for a call that is already over, and never twice from
 * a second tab or a repeated delivery.
 */
import { beforeEach, describe, expect, it, vi } from "vitest";

const toast = vi.hoisted(() => vi.fn());
vi.mock("sonner", () => ({ toast }));
vi.mock("../i18n", () => ({ default: { t: (k: string) => k } }));

import {
  ENDING_TOAST_MS,
  resetMeetingEndingNoticesForTests,
  showMeetingEndingNotice,
} from "./meetingEndingNotice";

const CALL = "33333333-3333-4333-8333-333333333333";
const inMinutes = (m: number) => new Date(Date.now() + m * 60_000).toISOString();

beforeEach(() => {
  toast.mockClear();
  resetMeetingEndingNoticesForTests();
});

describe("showMeetingEndingNotice", () => {
  it("raises one top-right toast that dismisses itself within 5 seconds", () => {
    expect(showMeetingEndingNotice({ callId: CALL, endsAt: inMinutes(10), title: "Weekly review" })).toBe(true);
    expect(toast).toHaveBeenCalledTimes(1);
    const [message, opts] = toast.mock.calls[0]!;
    expect(message).toBe("meetings:endingSoon.message");
    expect(opts).toMatchObject({ position: "top-right", closeButton: false, description: "Weekly review" });
    expect(opts.duration).toBeLessThanOrEqual(5_000);
    expect(ENDING_TOAST_MS).toBeLessThanOrEqual(5_000);
  });

  it("shows once per end time however many times it is delivered", () => {
    const endsAt = inMinutes(9);
    expect(showMeetingEndingNotice({ callId: CALL, endsAt })).toBe(true);
    expect(showMeetingEndingNotice({ callId: CALL, endsAt })).toBe(false);
    expect(showMeetingEndingNotice({ callId: CALL, endsAt })).toBe(false);
    expect(toast).toHaveBeenCalledTimes(1);
  });

  it("stays quiet in a second tab that already saw it (shared storage)", () => {
    const endsAt = inMinutes(9);
    showMeetingEndingNotice({ callId: CALL, endsAt });
    // A second tab has its own module state but the same localStorage.
    vi.resetModules();
    return import("./meetingEndingNotice").then((fresh) => {
      expect(fresh.showMeetingEndingNotice({ callId: CALL, endsAt })).toBe(false);
      expect(toast).toHaveBeenCalledTimes(1);
    });
  });

  it("warns again for a MOVED end time, never for the old one twice", () => {
    expect(showMeetingEndingNotice({ callId: CALL, endsAt: inMinutes(9) })).toBe(true);
    expect(showMeetingEndingNotice({ callId: CALL, endsAt: inMinutes(8) })).toBe(true);
    expect(toast).toHaveBeenCalledTimes(2);
  });

  it("ignores a call that is already over or has an unreadable end", () => {
    expect(showMeetingEndingNotice({ callId: CALL, endsAt: inMinutes(-1) })).toBe(false);
    expect(showMeetingEndingNotice({ callId: CALL, endsAt: "not a date" })).toBe(false);
    expect(toast).not.toHaveBeenCalled();
  });

  it("still dedupes within the page when storage throws", () => {
    const spy = vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new Error("blocked");
    });
    const endsAt = inMinutes(9);
    expect(showMeetingEndingNotice({ callId: CALL, endsAt })).toBe(true);
    expect(showMeetingEndingNotice({ callId: CALL, endsAt })).toBe(false);
    spy.mockRestore();
  });
});
