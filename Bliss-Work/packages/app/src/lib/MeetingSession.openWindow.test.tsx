/**
 * Electron opens a meeting in its own window by call id. The caller's explicit
 * Voice/Video choice has to ride along, and a caller that made none must send
 * nothing (the call row's media type then decides).
 */
import { renderHook } from "@testing-library/react";
import type { ReactNode } from "react";
import { MemoryRouter } from "react-router-dom";
import { describe, expect, it, vi } from "vitest";
import type { CallDTO } from "@taskboard/shared";
import { MeetingSessionProvider, useMeetingSession } from "./MeetingSession";

const rt = vi.hoisted(() => ({ openMeetingWindow: vi.fn() }));
vi.mock("./runtime", () => ({ useRuntime: () => ({ config: { openMeetingWindow: rt.openMeetingWindow } }) }));

const CALL = { id: "00000000-0000-4000-8000-000000000001", kind: "DIRECT", scheduledAt: null, media: "audio" } as CallDTO;

const wrapper = ({ children }: { children: ReactNode }) => (
  <MemoryRouter>
    <MeetingSessionProvider>{children}</MeetingSessionProvider>
  </MemoryRouter>
);

describe("MeetingSession.enter on Electron", () => {
  it("hands the explicit media choice to the new window", () => {
    const { result } = renderHook(() => useMeetingSession(), { wrapper });
    result.current.enter(CALL, undefined, "voice");
    expect(rt.openMeetingWindow).toHaveBeenLastCalledWith(CALL.id, "voice");
  });

  it("sends no media when the caller made no choice", () => {
    const { result } = renderHook(() => useMeetingSession(), { wrapper });
    result.current.enter(CALL);
    expect(rt.openMeetingWindow).toHaveBeenLastCalledWith(CALL.id, undefined);
  });
});
