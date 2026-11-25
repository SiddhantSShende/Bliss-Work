/** call.ending_soon through the real socket bridge: shown live, never from a replay. */
import { act, render } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { EventType, type ServerEvent, type WsEventMeta } from "@taskboard/shared";
import { WsEventBridge } from "./queryBridge";

const ws = vi.hoisted(() => ({ emit: undefined as ((e: unknown, meta?: WsEventMeta) => void) | undefined }));
const show = vi.hoisted(() => vi.fn());
vi.mock("./meetingEndingNotice", () => ({ showMeetingEndingNotice: show }));
vi.mock("sonner", () => ({ toast: Object.assign(vi.fn(), { info: vi.fn(), error: vi.fn(), success: vi.fn() }) }));
vi.mock("./runtime", () => ({
  useRuntime: () => ({
    config: {},
    api: { call: () => new Promise(() => {}) },
    ws: {
      connect: () => Promise.resolve(),
      close: () => {},
      onStatus: () => () => {},
      on: (cb: (e: unknown, meta?: WsEventMeta) => void) => {
        ws.emit = cb;
        return () => {};
      },
    },
  }),
}));
vi.mock("../store/session", () => ({
  useSession: Object.assign(
    (sel: (s: { user: { id: string; orgId: string } }) => unknown) => sel({ user: { id: "u", orgId: "o" } }),
    { getState: () => ({ user: { id: "u", orgId: "o" } }) },
  ),
}));

const endingSoon = (): ServerEvent =>
  ({
    type: EventType.CallEndingSoon,
    eventId: "55555555-5555-4555-8555-555555555555",
    occurredAt: new Date().toISOString(),
    orgId: "66666666-6666-4666-8666-666666666666",
    callId: "33333333-3333-4333-8333-333333333333",
    kind: "MEETING",
    title: "Weekly review",
    endsAt: "2031-03-14T10:30:00.000Z",
  }) as ServerEvent;

beforeEach(() => {
  show.mockClear();
  render(
    <QueryClientProvider client={new QueryClient()}>
      <MemoryRouter>
        <WsEventBridge />
      </MemoryRouter>
    </QueryClientProvider>,
  );
});

describe("WsEventBridge — call.ending_soon", () => {
  it("raises the notice for the end time the server named", () => {
    act(() => ws.emit?.(endingSoon()));
    expect(show).toHaveBeenCalledWith({
      callId: "33333333-3333-4333-8333-333333333333",
      endsAt: "2031-03-14T10:30:00.000Z",
      title: "Weekly review",
    });
  });

  it("never raises it from the reconnect replay", () => {
    act(() => ws.emit?.(endingSoon(), { replayed: true }));
    expect(show).not.toHaveBeenCalled();
  });
});
