/** The length picker offers only what the plan allows; "No end time" is gone once the cap is known. */
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

const h = vi.hoisted(() => ({
  api: { meetingLimits: vi.fn(), scheduleChannelCall: vi.fn(), scheduleDirectCall: vi.fn() },
}));
vi.mock("../lib/runtime", () => ({ useRuntime: () => ({ api: h.api, config: {} }) }));
vi.mock("sonner", () => ({ toast: Object.assign(vi.fn(), { error: vi.fn(), success: vi.fn() }) }));

import { ScheduleCallDialog } from "./ScheduleCallDialog";

function open() {
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <ScheduleCallDialog scope={{ kind: "channel", channelId: "c1" }} onClose={() => {}} />
    </QueryClientProvider>,
  );
}
const lengths = () => ["15m", "30m", "1h", "2h", "3h", "No end time"].filter((l) => screen.queryByRole("button", { name: l }));

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("ScheduleCallDialog length picker", () => {
  it("free plan: 15m, 30m, 1h only, with the plan message", async () => {
    h.api.meetingLimits.mockResolvedValue({ maxMinutes: 60, paid: false });
    open();
    expect(await screen.findByText("Your current plan supports meetings up to 60 minutes.")).toBeInTheDocument();
    expect(lengths()).toEqual(["15m", "30m", "1h"]);
  });

  it("paid plan: up to 3h, with the paid message", async () => {
    h.api.meetingLimits.mockResolvedValue({ maxMinutes: 180, paid: true });
    open();
    expect(await screen.findByText("Meetings can be scheduled for up to 180 minutes.")).toBeInTheDocument();
    expect(lengths()).toEqual(["15m", "30m", "1h", "2h", "3h"]);
  });

  it("sends the chosen length", async () => {
    h.api.meetingLimits.mockResolvedValue({ maxMinutes: 180, paid: true });
    h.api.scheduleChannelCall.mockResolvedValue({ id: "x" });
    open();
    await screen.findByRole("button", { name: "3h" });
    await userEvent.click(screen.getByRole("button", { name: "3h" }));
    await userEvent.click(screen.getByRole("button", { name: /start now/i }));
    await waitFor(() =>
      expect(h.api.scheduleChannelCall).toHaveBeenCalledWith("c1", expect.objectContaining({ durationMinutes: 180 })),
    );
  });

  it("limits unknown (not loaded): nothing is blocked client-side, 3h is not offered", async () => {
    h.api.meetingLimits.mockRejectedValue(new Error("down"));
    open();
    expect(lengths()).toEqual(["15m", "30m", "1h", "2h", "No end time"]);
  });
});
