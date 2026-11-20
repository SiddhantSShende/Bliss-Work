/**
 * The desktop status pill is the persistent "you are in a meeting" indicator.
 * Its title/timer must lead back into THAT meeting — the one whose window pushed
 * the status — and nothing else.
 */
import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { MeetingWindowStatus } from "../platform";
import { MeetingWindowStatusBar } from "./MeetingWindowStatusBar";

const runtime = vi.hoisted(() => ({ config: {} as Record<string, unknown> }));
vi.mock("../lib/runtime", () => ({ useRuntime: () => ({ config: runtime.config }) }));

const CALL_A = "33333333-3333-4333-8333-333333333333";
const CALL_B = "44444444-4444-4444-8444-444444444444";

const status = (over: Partial<MeetingWindowStatus> = {}): MeetingWindowStatus => ({
  callId: CALL_A,
  title: "Design review",
  micOn: true,
  camOn: true,
  participantCount: 3,
  ...over,
});

describe("MeetingWindowStatusBar", () => {
  let pushStatus: (s: MeetingWindowStatus) => void;
  let closeWindow: (callId: string) => void;
  const openMeetingWindow = vi.fn();

  beforeEach(() => {
    openMeetingWindow.mockReset();
    runtime.config = {
      openMeetingWindow,
      onMeetingWindowStatus: (cb: (s: MeetingWindowStatus) => void) => {
        pushStatus = cb;
        return () => undefined;
      },
      onMeetingWindowClosed: (cb: (callId: string) => void) => {
        closeWindow = cb;
        return () => undefined;
      },
    };
  });

  it("renders nothing until a meeting window reports in", () => {
    render(<MeetingWindowStatusBar />);
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("opens the meeting whose window pushed the status, and only that one", async () => {
    render(<MeetingWindowStatusBar />);
    act(() => pushStatus(status({ callId: CALL_A })));

    await userEvent.click(screen.getByRole("button", { name: /Design review/ }));
    expect(openMeetingWindow).toHaveBeenCalledTimes(1);
    expect(openMeetingWindow).toHaveBeenCalledWith(CALL_A);

    // A different meeting becomes the live one: the same control now targets it.
    act(() => pushStatus(status({ callId: CALL_B, title: "Standup" })));
    await userEvent.click(screen.getByRole("button", { name: /Standup/ }));
    expect(openMeetingWindow).toHaveBeenLastCalledWith(CALL_B);
  });

  it("is a pointer-cursor, hoverable control", () => {
    render(<MeetingWindowStatusBar />);
    act(() => pushStatus(status()));
    const control = screen.getByRole("button", { name: /Design review/ });
    expect(control.className).toContain("cursor-pointer");
    expect(control.className).toContain("hover:");
  });

  it("goes away when that meeting's window closes, leaving nothing to click", () => {
    render(<MeetingWindowStatusBar />);
    act(() => pushStatus(status({ callId: CALL_A })));
    act(() => closeWindow(CALL_B)); // someone else's window: no effect
    expect(screen.getByRole("button", { name: /Design review/ })).toBeTruthy();
    act(() => closeWindow(CALL_A));
    expect(screen.queryByRole("button", { name: /Design review/ })).toBeNull();
  });
});
