/**
 * A ring that opened while the socket was down is recovered on reconnect
 * (myRingingCalls). It must reach the popup in the same shape as a live
 * CallRing: an ad-hoc call as a call (Accept/Decline, taken as placed), not as
 * a meeting card with a Video/Voice picker.
 */
import { act, render } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CallDTO, WsStatus } from "@taskboard/shared";
import { RESYNC_MAX_DELAY_MS } from "./reconnectResync";
import { onIncomingMeetingAnnounced } from "./MeetingSession";
import { WsEventBridge } from "./queryBridge";

const rt = vi.hoisted(() => ({
  status: undefined as ((s: WsStatus) => void) | undefined,
  ringing: [] as unknown[],
}));

vi.mock("sonner", () => ({ toast: Object.assign(() => {}, { info: () => {}, error: () => {}, success: () => {} }) }));
vi.mock("./runtime", () => ({
  useRuntime: () => ({
    config: {},
    api: { myRingingCalls: () => Promise.resolve(rt.ringing) },
    ws: {
      connect: () => Promise.resolve(),
      close: () => {},
      on: () => () => {},
      onStatus: (cb: (s: WsStatus) => void) => {
        rt.status = cb;
        return () => {};
      },
    },
  }),
}));
vi.mock("../store/session", () => ({
  useSession: Object.assign(
    (sel: (s: { user: { id: string; orgId: string } }) => unknown) => sel({ user: { id: "me", orgId: "org" } }),
    { getState: () => ({ user: { id: "me", orgId: "org" } }) },
  ),
}));

const row = (over: Partial<CallDTO>): CallDTO =>
  ({
    id: "00000000-0000-4000-8000-000000000001",
    orgId: "00000000-0000-4000-8000-000000000999",
    kind: "DIRECT",
    title: "",
    media: "audio",
    createdBy: "00000000-0000-4000-8000-000000000002",
    scheduledAt: null,
    status: "LIVE",
    participants: [],
    ...over,
  }) as CallDTO;

const emit = (s: WsStatus) => act(() => rt.status?.(s));

async function recover(calls: CallDTO[]) {
  rt.ringing = calls;
  const seen: Array<{ callId: string; adhoc: unknown; ringing?: boolean }> = [];
  const off = onIncomingMeetingAnnounced((callId, _title, adhoc, ringing) => seen.push({ callId, adhoc, ringing }));
  render(
    <QueryClientProvider client={new QueryClient()}>
      <MemoryRouter>
        <WsEventBridge />
      </MemoryRouter>
    </QueryClientProvider>,
  );
  emit("open");
  emit("closed");
  emit("open");
  await act(async () => {
    await vi.advanceTimersByTimeAsync(RESYNC_MAX_DELAY_MS);
  });
  off();
  return seen;
}

beforeEach(() => {
  vi.useFakeTimers();
  rt.status = undefined;
});
afterEach(() => vi.useRealTimers());

describe("WsEventBridge ring recovery", () => {
  it("announces a recovered ad-hoc call as an ad-hoc ring", async () => {
    const seen = await recover([row({ kind: "DIRECT", scheduledAt: null })]);
    expect(seen).toEqual([{ callId: "00000000-0000-4000-8000-000000000001", adhoc: {}, ringing: true }]);
  });

  it("still announces a recovered meeting as a plain ringing meeting card", async () => {
    const seen = await recover([row({ kind: "MEETING", title: "Standup", media: "video" })]);
    expect(seen).toEqual([{ callId: "00000000-0000-4000-8000-000000000001", adhoc: undefined, ringing: true }]);
  });
});
