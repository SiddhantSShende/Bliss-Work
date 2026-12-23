/**
 * A-09: the call / meeting notices are role="alertdialog" but used to leave focus wherever it was. Now focus moves to the
 * primary action when nothing is focused, is NOT stolen from a field the user is typing in, and the notice is announced
 * through a live region either way.
 */
import { act, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CallDTO } from "@taskboard/shared";
import { announceIncomingMeeting } from "../lib/MeetingSession";
import { announceScheduledMeeting } from "../lib/scheduledMeetingNotice";
import { IncomingMeetingNotice } from "./IncomingMeetingNotice";
import { ScheduledMeetingNotice } from "./ScheduledMeetingNotice";

const api = vi.hoisted(() => ({ call: vi.fn(), declineCall: vi.fn() }));
vi.mock("../lib/runtime", () => ({ useRuntime: () => ({ api, config: {} }) }));

const CALL = "33333333-3333-4333-8333-333333333333";
const ORG = "66666666-6666-4666-8666-666666666666";
const ADA = "22222222-2222-4222-8222-222222222222";
const row = (over: Partial<CallDTO> = {}): CallDTO => ({
  id: CALL, orgId: ORG, kind: "DIRECT", title: "Call", media: "audio", createdBy: ADA, status: "LIVE",
  createdAt: "2031-03-01T08:00:00.000Z",
  participants: [{ userId: ADA, orgId: ORG, role: "HOST", username: "ada", external: false }],
  activeShares: [], channelIds: [], ...over,
});

const mount = (ui: React.ReactElement) =>
  render(<QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>{ui}</QueryClientProvider>);

beforeEach(() => {
  api.call.mockReset().mockResolvedValue(row());
  api.declineCall.mockReset().mockResolvedValue(undefined);
  (document.activeElement as HTMLElement | null)?.blur?.();
});
afterEach(() => vi.useRealTimers());

describe("incoming call notice", () => {
  it("moves focus to Accept when nothing else has focus", async () => {
    mount(<IncomingMeetingNotice />);
    act(() => announceIncomingMeeting(CALL, "Conference call", { actorName: "Ada" }));
    const accept = await screen.findByRole("button", { name: "Accept" });
    expect(accept).toHaveFocus();
  });

  it("does NOT steal focus from a field the user is typing in", async () => {
    mount(
      <>
        <textarea aria-label="draft" />
        <IncomingMeetingNotice />
      </>,
    );
    const draft = screen.getByLabelText("draft");
    draft.focus();
    act(() => announceIncomingMeeting(CALL, "Conference call", { actorName: "Ada" }));
    await screen.findByRole("button", { name: "Accept" });
    expect(draft).toHaveFocus();
  });

  it("is announced through an alert live region", async () => {
    mount(<IncomingMeetingNotice />);
    act(() => announceIncomingMeeting(CALL, "Conference call", { actorName: "Ada" }));
    await screen.findByRole("button", { name: "Accept" });
    const alert = screen.getAllByRole("alert").find((el) => el.classList.contains("sr-only"));
    expect(alert).toBeDefined();
    expect(alert!.textContent!.length).toBeGreaterThan(0);
  });
});

describe("scheduled meeting notice", () => {
  it("focuses Join Meeting when idle and announces itself as a status", async () => {
    mount(<ScheduledMeetingNotice />);
    act(() =>
      announceScheduledMeeting({
        eventId: "55555555-5555-4555-8555-555555555555",
        callId: CALL,
        title: "Design review",
        scheduledAt: new Date(2031, 2, 14, 9, 30).toISOString(),
      }),
    );
    const join = await screen.findByRole("button", { name: "Join Meeting" });
    expect(join).toHaveFocus();
    expect(screen.getAllByRole("status").some((el) => el.classList.contains("sr-only"))).toBe(true);
  });
});
