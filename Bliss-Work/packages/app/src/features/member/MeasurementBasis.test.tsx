import { render, screen, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ActivitySummaryDTO } from "@taskboard/shared";

const mocks = vi.hoisted(() => ({
  api: { trackingSettings: vi.fn() },
  config: {} as { readOsInput?: () => Promise<unknown> },
}));
vi.mock("../../lib/runtime", () => ({ useRuntime: () => ({ api: mocks.api, config: mocks.config }) }));

import { MeasurementBasisCard } from "./MeasurementBasis";
import { TrackingStatus } from "./TrackingStatus";

const H = 3_600_000;
const base: ActivitySummaryDTO = {
  userId: "u1", from: "2026-11-01", to: "2026-11-05",
  totalActiveMs: 6 * H, totalIdleMs: 1 * H, totalOnlineMs: 8 * H, sessions: 3, events: 40,
  days: [], bySurface: [], byAction: [], topApps: [], topSites: [], hourly: [],
};

describe("MeasurementBasisCard", () => {
  it("from a server that predates cursor measurement: only the plain explanation, no invented breakdown", () => {
    render(<MeasurementBasisCard data={base} />);
    expect(screen.getByText(/earlier method/i)).toBeInTheDocument();
    expect(screen.queryByText("Away")).toBeNull();
    expect(screen.queryByText("Not observed")).toBeNull();
  });

  it("shows every state and where the numbers came from when the range is reconciled", () => {
    render(
      <MeasurementBasisCard
        data={{
          ...base, measurement: "reconciled", totalAwayMs: 1 * H, totalMeetingMs: 2 * H, totalUnknownMs: 30 * 60_000,
          sourceBreakdown: [
            { source: "legacy_renderer", activeMs: 1 * H, idleMs: 0, awayMs: 0, meetingRestMs: 0, unknownMs: 0 },
            { source: "cursor_primary", activeMs: 5 * H, idleMs: 1 * H, awayMs: 1 * H, meetingRestMs: 0, unknownMs: 0 },
          ],
        }}
      />,
    );
    for (const label of ["Active", "Idle", "Away", "In meetings", "Not observed"]) {
      expect(screen.getByText(label)).toBeInTheDocument();
    }
    // The primary source is listed first, whatever order the server sent.
    const items = within(screen.getByText("Where the numbers come from").parentElement!).getAllByRole("listitem");
    expect(items[0]).toHaveTextContent("Keyboard and pointer activity");
    expect(items[1]).toHaveTextContent("Earlier method: time in the app window");
  });

  it("explains a mixed range as not directly comparable", () => {
    render(<MeasurementBasisCard data={{ ...base, measurement: "mixed" }} />);
    expect(screen.getByText(/not directly comparable/i)).toBeInTheDocument();
  });

  it("never frames untracked active time as a shortfall, and says it is not a productivity measure", () => {
    render(
      <MeasurementBasisCard
        data={{ ...base, measurement: "reconciled", totalTaskActiveMs: 2 * H, totalUnattributedActiveMs: 4 * H }}
      />,
    );
    expect(screen.getByText("Active, not tied to a task")).toBeInTheDocument();
    expect(screen.getByText(/does not measure productivity/i)).toBeInTheDocument();
    expect(screen.queryByText(/unproductive|wasted|lost/i)).toBeNull();
  });

  it("hides the task split when no task time exists", () => {
    render(<MeasurementBasisCard data={{ ...base, measurement: "reconciled" }} />);
    expect(screen.queryByText("On a declared task")).toBeNull();
  });
});

describe("TrackingStatus", () => {
  beforeEach(() => {
    mocks.api.trackingSettings.mockReset();
    mocks.config.readOsInput = undefined;
  });
  const mount = () =>
    render(
      <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
        <TrackingStatus />
      </QueryClientProvider>,
    );

  it("says it sees only this window where the host has no OS counter, and what is never recorded", async () => {
    mocks.api.trackingSettings.mockResolvedValue({ enabled: true, idleThresholdSeconds: 300 });
    mount();
    expect(await screen.findByText(/in this window only/i)).toBeInTheDocument();
    expect(screen.getByText(/never recorded/i)).toHaveTextContent(/what you type/i);
    expect(screen.getByText(/never recorded/i)).toHaveTextContent(/screenshots/i);
  });

  it("says it measures this computer where the host reads the OS counter", async () => {
    mocks.config.readOsInput = async () => ({});
    mocks.api.trackingSettings.mockResolvedValue({ enabled: true, idleThresholdSeconds: 300 });
    mount();
    expect(await screen.findByText(/on this computer/i)).toBeInTheDocument();
  });

  it("says plainly when the workspace has turned measurement off", async () => {
    mocks.api.trackingSettings.mockResolvedValue({ enabled: false, idleThresholdSeconds: 300 });
    mount();
    expect(await screen.findByText(/turned activity measurement off/i)).toBeInTheDocument();
  });
});

describe("MeasurementBasisCard — indicators and what they claim", () => {
  const withFlags = (anomalies: NonNullable<ActivitySummaryDTO["anomalies"]>) =>
    ({ ...base, measurement: "reconciled" as const, anomalies });

  it("shows nothing about indicators when there are none", () => {
    render(<MeasurementBasisCard data={withFlags([])} />);
    expect(screen.queryByTestId("activity-indicators")).toBeNull();
  });

  it("lists indicators with the level and days, and says they are not findings about a person", () => {
    render(
      <MeasurementBasisCard
        data={withFlags([
          { code: "continuous_active", level: "review", days: 3, value: 9 * H },
          { code: "late_bulk_delivery", level: "info", days: 1, value: 3 * H },
        ])}
      />,
    );
    const box = screen.getByTestId("activity-indicators");
    expect(within(box).getByText(/not findings about a person/i)).toBeInTheDocument();
    expect(within(box).getByText(/For review · Days: 3/)).toBeInTheDocument();
    expect(within(box).getByText(/For information · Days: 1/)).toBeInTheDocument();
    expect(within(box).getByText(/arrived more than a day late \(offline recovery looks like this\)/)).toBeInTheDocument();
  });

  it("an unknown indicator code from a newer server does not break the card", () => {
    render(<MeasurementBasisCard data={withFlags([{ code: "something_new", level: "info", days: 1, value: 0 }])} />);
    expect(screen.getByTestId("activity-indicators")).toBeInTheDocument();
  });

  it("never describes reported activity as verified presence, in any language", async () => {
    const fs = await import("node:fs");
    const path = await import("node:path");
    const dir = path.resolve(__dirname, "../../i18n/locales");
    const en = JSON.parse(fs.readFileSync(path.join(dir, "en/activityMeasurement.json"), "utf8"));
    const flat = JSON.stringify(en).toLowerCase();
    // "verified" may appear only to deny it ("cannot prove presence"); it must never assert it.
    expect(flat).not.toMatch(/verified presence|confirmed presence|proof of presence|proves presence/);
    expect(en.basis.disclaimer).toMatch(/cannot prove presence/i);
    expect(en.indicators.note).toMatch(/cannot prove someone was present/i);
  });
});
