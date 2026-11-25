/**
 * The room-side reconcile: a late joiner, or someone whose socket missed the push,
 * still gets ONE notice, measured from the server's scheduled end.
 */
import { renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const show = vi.hoisted(() => vi.fn());
vi.mock("../lib/meetingEndingNotice", async (orig) => ({
  ...(await orig<typeof import("../lib/meetingEndingNotice")>()),
  showMeetingEndingNotice: show,
}));

import { useMeetingEndingNotice } from "./useMeetingEndingNotice";

const inMinutes = (m: number) => new Date(Date.now() + m * 60_000).toISOString();
const live = (endsAt: string | null) => ({ id: "c1", title: "Sync", status: "LIVE", endsAt });

beforeEach(() => show.mockClear());

describe("useMeetingEndingNotice", () => {
  it("warns a participant who is in the room with under ten minutes left", () => {
    renderHook(() => useMeetingEndingNotice(live(inMinutes(7)), true));
    expect(show).toHaveBeenCalledWith(expect.objectContaining({ callId: "c1", title: "Sync" }));
  });

  it("says nothing with more than ten minutes left", () => {
    renderHook(() => useMeetingEndingNotice(live(inMinutes(30)), true));
    expect(show).not.toHaveBeenCalled();
  });

  it.each([
    ["not in the room yet", live(inMinutes(5)), false],
    ["no scheduled end", live(null), true],
    ["already past its end", live(inMinutes(-2)), true],
    ["cancelled", { ...live(inMinutes(5)), status: "CANCELLED" }, true],
    ["ended", { ...live(inMinutes(5)), status: "ENDED" }, true],
  ])("says nothing when %s", (_name, call, inRoom) => {
    renderHook(() => useMeetingEndingNotice(call, inRoom));
    expect(show).not.toHaveBeenCalled();
  });

  it("recomputes from a changed end time", () => {
    const { rerender } = renderHook(({ c }) => useMeetingEndingNotice(c, true), {
      initialProps: { c: live(inMinutes(30)) },
    });
    expect(show).not.toHaveBeenCalled();
    rerender({ c: live(inMinutes(8)) });
    expect(show).toHaveBeenCalledTimes(1);
  });
});
