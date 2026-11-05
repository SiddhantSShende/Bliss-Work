import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ api: { trackingSettings: vi.fn(), updateTrackingSettings: vi.fn() } }));
vi.mock("../lib/runtime", () => ({ useRuntime: () => ({ api: mocks.api, config: {} }) }));

import { TrackingSettingsCard } from "./TrackingSettingsCard";

function mount() {
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <TrackingSettingsCard />
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  mocks.api.trackingSettings.mockReset().mockResolvedValue({ enabled: true, idleThresholdSeconds: 300 });
  mocks.api.updateTrackingSettings.mockReset().mockImplementation(async (b) => b);
});

describe("TrackingSettingsCard", () => {
  it("shows the current switch and threshold", async () => {
    mount();
    expect(await screen.findByRole("checkbox")).toBeChecked();
    expect(screen.getByRole("combobox")).toHaveValue("5");
  });

  it("saves a new idle threshold in seconds, keeping the switch as it is", async () => {
    mount();
    await userEvent.selectOptions(await screen.findByRole("combobox"), "15");
    await waitFor(() =>
      expect(mocks.api.updateTrackingSettings).toHaveBeenCalledWith({ enabled: true, idleThresholdSeconds: 900 }),
    );
    expect(await screen.findByText(/Saved/)).toBeInTheDocument();
  });

  it("turning it off says what that does and what it leaves alone", async () => {
    mount();
    await userEvent.click(await screen.findByRole("checkbox"));
    await waitFor(() =>
      expect(mocks.api.updateTrackingSettings).toHaveBeenCalledWith({ enabled: false, idleThresholdSeconds: 300 }),
    );
    expect(await screen.findByText(/Earlier records are kept/)).toBeInTheDocument();
    expect(screen.getByRole("combobox")).toBeDisabled();
  });

  it("says so when the save fails, and leaves the shown value as the server has it", async () => {
    mocks.api.updateTrackingSettings.mockRejectedValue(new Error("403"));
    mount();
    await userEvent.click(await screen.findByRole("checkbox"));
    expect(await screen.findByText(/Could not save/)).toBeInTheDocument();
    expect(screen.getByRole("checkbox")).toBeChecked();
  });

  it("offers a threshold the server already holds even if it is not one of the usual steps", async () => {
    mocks.api.trackingSettings.mockResolvedValue({ enabled: true, idleThresholdSeconds: 420 });
    mount();
    expect(await screen.findByRole("combobox")).toHaveValue("7");
  });
});
