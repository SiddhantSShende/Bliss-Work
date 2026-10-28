/**
 * The meeting window / tab is opened by id alone, so its URL is the only place
 * a Voice choice can ride. Absent that, the call row decides inside CallRoom.
 */
import { render } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { describe, expect, it, vi } from "vitest";
import type { CallDTO } from "@taskboard/shared";

const h = vi.hoisted(() => ({ room: vi.fn(), call: vi.fn() }));
vi.mock("../features/CallRoomLazy", () => ({
  CallRoom: (props: { autoJoin?: string }) => {
    h.room(props.autoJoin);
    return null;
  },
}));
vi.mock("../lib/runtime", () => ({
  useRuntime: () => ({ api: { call: h.call }, config: { kind: "desktop" } }),
  useConnectEventBridge: () => {},
}));

import { CallWindow } from "./CallWindow";

const CALL = {
  id: "00000000-0000-4000-8000-000000000001",
  kind: "DIRECT",
  scheduledAt: null,
  media: "video",
  status: "LIVE",
  title: "",
  participants: [],
} as unknown as CallDTO;

async function open(search: string) {
  h.room.mockClear();
  h.call.mockResolvedValue(CALL);
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <MemoryRouter initialEntries={[`/call/${CALL.id}${search}`]}>
        <Routes>
          <Route path="/call/:callId" element={<CallWindow />} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  );
  await vi.waitFor(() => expect(h.room).toHaveBeenCalled());
  return h.room.mock.lastCall![0];
}

describe("CallWindow", () => {
  it("passes an explicit Voice choice to the room", async () => {
    expect(await open("?opened=1&media=voice")).toBe("voice");
  });

  it("passes nothing when only a call id was given — the call row decides", async () => {
    expect(await open("?opened=1")).toBeUndefined();
  });

  it("does not turn an explicit Video choice into a join mode — only Voice can restrict", async () => {
    expect(await open("?opened=1&media=video")).toBeUndefined();
  });

  it("ignores an unknown media value", async () => {
    expect(await open("?opened=1&media=screen")).toBeUndefined();
  });
});
