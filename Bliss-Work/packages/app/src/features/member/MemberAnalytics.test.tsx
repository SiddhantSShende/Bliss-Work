import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ActivitySummaryDTO, TimelineEntry } from "@taskboard/shared";

const mocks = vi.hoisted(() => ({ activitySummary: vi.fn(), activityTimeline: vi.fn() }));
vi.mock("../../lib/runtime", () => ({
  useRuntime: () => ({ api: mocks }),
}));

import { computeRange } from "../../lib/dateRange";
import { MemberAnalytics } from "./MemberAnalytics";
import { TodayWorkBody } from "./MemberAnalyticsParts";

const hourly = Array.from({ length: 7 }, () => new Array<number>(24).fill(0));
hourly[0]![10] = 3_600_000; // Monday 10:00

function summary(over: Partial<ActivitySummaryDTO> = {}): ActivitySummaryDTO {
  return {
    userId: "u1", from: "2026-09-08", to: "2026-10-07",
    timeZone: "UTC",
    totalActiveMs: 16 * 3_600_000, totalIdleMs: 4 * 3_600_000, totalOnlineMs: 0,
    sessions: 217, events: 3702,
    days: [{ day: "2026-10-05", activeMs: 3_600_000, idleMs: 600_000, onlineMs: 0, sessions: 3, events: 40 }],
    bySurface: [], byAction: [], topApps: [], topSites: [], hourly,
    ...over,
  };
}

const focus: TimelineEntry = {
  id: "a1", occurredAt: "2026-10-06T11:34:00.000Z", source: "desktop", category: "app",
  action: "app.focus", surface: null, targetKind: "app", targetId: "chrome.exe",
  durationMs: 3_000, detail: null,
};

function mount() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <MemberAnalytics userId="me" />
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  mocks.activitySummary.mockReset().mockResolvedValue(summary());
  mocks.activityTimeline.mockReset().mockResolvedValue({ entries: [focus], nextCursor: null });
});

describe("Analytics tab", () => {
  it("renders the four summary cards and every section from the existing summary", async () => {
    mount();
    await screen.findAllByText("217");
    for (const label of ["Active Time", "Sessions", "Events", "Last Active"]) {
      expect(screen.getAllByText(label).length).toBeGreaterThan(0);
    }
    expect(screen.getByText("3702")).toBeInTheDocument();
    for (const title of ["Activity Distribution", "Work Rhythm Insights", "Patterns Worth a Second Look", "Activity Overview", "Top Applications", "Today's Work", "When They Work", "Activity Trend"]) {
      expect(screen.getByRole("heading", { name: title })).toBeInTheDocument();
    }
    expect(screen.getByText("Activity heatmap — darker means more activity")).toBeInTheDocument();
  });

  it("keeps the three range controls and re-queries the summary when one is chosen", async () => {
    const user = userEvent.setup();
    mount();
    await screen.findAllByText("217");
    expect(screen.getAllByRole("tab").map((t) => t.textContent)).toEqual(["Last 7 days", "Last 30 days", "Last 90 days"]);

    mocks.activitySummary.mockClear();
    await user.click(screen.getByRole("tab", { name: "Last 7 days" }));
    await waitFor(() => expect(mocks.activitySummary).toHaveBeenCalled());
    const [id, range] = mocks.activitySummary.mock.calls[0]!;
    expect(id).toBe("me");
    const spanDays = (Date.parse(range.to) - Date.parse(range.from)) / 86_400_000;
    expect(spanDays).toBe(6);
  });

  it("shows a real comparison only when the previous period has data", async () => {
    mocks.activitySummary.mockImplementation(async (_u: string, r: { to: string }) =>
      // The previous window is the one that ends before the current one starts.
      r.to < computeRange("30d").to ? summary({ sessions: 210 }) : summary());
    mount();
    // 217 vs 210 sessions; active time and events are unchanged, so show no figure.
    expect(await screen.findByText("3%")).toBeInTheDocument();
    expect(screen.getByText("3%").parentElement).toHaveTextContent("vs previous period");
    expect(screen.getAllByText(/vs previous period/)).toHaveLength(1);
  });

  it("omits the comparison when there is nothing earlier to compare with", async () => {
    mocks.activitySummary.mockImplementation(async (_u: string, r: { to: string }) =>
      r.to < computeRange("30d").to ? summary({ totalActiveMs: 0, sessions: 0, events: 0 }) : summary());
    mount();
    await screen.findAllByText("217");
    expect(screen.queryByText(/vs previous period/)).toBeNull();
  });

  it("says so, instead of inventing rows, when the summary carries no application data", async () => {
    mount();
    expect(await screen.findByText("No application data for this period.")).toBeInTheDocument();
  });

  it("draws the top applications when the summary provides them", async () => {
    mocks.activitySummary.mockResolvedValue(
      summary({ topApps: [{ key: "chrome.exe", label: "", valueMs: 4 * 3_600_000, count: 0 }] }),
    );
    mount();
    const card = (await screen.findByRole("heading", { name: "Top Applications" })).closest("div.flex-col") as HTMLElement;
    expect(await within(card).findByText("Google Chrome")).toBeInTheDocument();
    expect(within(card).getByText("4h")).toBeInTheDocument();
    expect(within(card).queryByText("No application data for this period.")).toBeNull();
  });

  it("shows the empty state, with the range controls still present, when there are no days", async () => {
    mocks.activitySummary.mockResolvedValue(summary({ days: [] }));
    mount();
    expect(await screen.findByText(/No activity in this period/)).toBeInTheDocument();
    expect(screen.getAllByRole("tab")).toHaveLength(3);
    expect(screen.getByRole("heading", { name: "Today's Work" })).toBeInTheDocument();
  });
});

describe("Today's Work", () => {
  it("uses the daily summary's measured durations and actual session count", () => {
    render(
      <TodayWorkBody
        data={summary({
          totalActiveMs: 60 * 60_000,
          totalIdleMs: 30 * 60_000,
          totalAwayMs: 10 * 60_000,
          totalMeetingMs: 0,
          sessions: 4,
        })}
        firstActivityAt="2026-12-02T08:15:00.000Z"
        lastActivityAt="2026-12-02T11:15:00.000Z"
        timeZone="UTC"
        isLoading={false}
        hasError={false}
        timelineLoading={false}
        timelineError={false}
      />,
    );
    expect(screen.getByText("1h")).toBeInTheDocument();
    expect(screen.getByText("30m")).toBeInTheDocument();
    expect(screen.getByText("10m")).toBeInTheDocument();
    expect(screen.getByText("4")).toBeInTheDocument();
    expect(screen.getByText("8:15 AM")).toBeInTheDocument();
    expect(screen.getByText("11:15 AM")).toBeInTheDocument();
    expect(screen.getByText(/member-specific timezone is unavailable/i)).toBeInTheDocument();
  });

  it("pages all of the reporting day to find its first/last event and uses summary session counts", async () => {
    const now = new Date();
    const today = new Date(Date.UTC(now.getUTCFullYear(), now.getUTCMonth(), now.getUTCDate()));
    const at = (hours: number, minutes = 0) => {
      const value = new Date(today);
      value.setUTCHours(hours, minutes);
      return value.toISOString();
    };
    const yesterday = new Date(today);
    yesterday.setUTCDate(yesterday.getUTCDate() - 1);
    mocks.activityTimeline.mockImplementation(async (_user: string, opts: { cursor?: string }) => {
      if (!opts.cursor) {
        return { entries: [{ ...focus, occurredAt: at(10) }], nextCursor: "older-page" };
      }
      return {
        entries: [
          { ...focus, id: "earlier", occurredAt: at(8) },
          { ...focus, id: "yesterday", occurredAt: yesterday.toISOString() },
        ],
        nextCursor: null,
      };
    });

    mount();
    expect(await screen.findByText("8:00 AM")).toBeInTheDocument();
    expect(screen.getByText("10:00 AM")).toBeInTheDocument();
    expect(await screen.findAllByText("217")).toHaveLength(2);
    expect(mocks.activityTimeline).toHaveBeenNthCalledWith(1, "me", { cursor: undefined, limit: 200 });
    expect(mocks.activityTimeline).toHaveBeenNthCalledWith(2, "me", { cursor: "older-page", limit: 200 });
  });
});

describe("Today's Work donut", () => {
  const props = {
    firstActivityAt: null, lastActivityAt: null, timeZone: "UTC",
    isLoading: false, hasError: false, timelineLoading: false, timelineError: false,
  };

  it("shows the summed duration in the centre and the same values in the legend and segments", () => {
    const { container } = render(
      <TodayWorkBody
        {...props}
        data={summary({ totalActiveMs: 84 * 60_000, totalIdleMs: 6 * 60_000, totalAwayMs: 0, totalMeetingMs: 30 * 60_000 })}
      />,
    );
    expect(screen.getByTestId("today-work-total")).toHaveTextContent("2h");
    const rows = Array.from(container.querySelectorAll("dl")[0]!.children).map((r) => r.textContent);
    expect(rows).toEqual(["Active1.4h", "Idle6m", "Away0", "In Meetings30m"]);
    // Zero-length categories draw no segment; the rest sum to the full ring.
    const segments = Array.from(container.querySelectorAll("svg circle[stroke-dasharray]"));
    expect(segments).toHaveLength(3);
    const sum = segments.reduce((acc, c) => acc + Number(c.getAttribute("stroke-dasharray")!.split(" ")[0]), 0);
    expect(sum).toBeCloseTo(2 * Math.PI * 48, 3);
  });

  it("shows 0m and no segments when every duration is zero or missing", () => {
    const { container } = render(<TodayWorkBody {...props} data={summary({ totalActiveMs: 0, totalIdleMs: 0 })} />);
    expect(screen.getByTestId("today-work-total")).toHaveTextContent("0m");
    expect(container.querySelectorAll("svg circle[stroke-dasharray]")).toHaveLength(0);
    expect(container.textContent).not.toMatch(/NaN|Infinity|undefined/);
  });

  it("copes with a missing summary and null optional fields", () => {
    const { container } = render(<TodayWorkBody {...props} data={undefined} />);
    expect(screen.getByTestId("today-work-total")).toHaveTextContent("0m");
    expect(screen.getByText(/member-specific timezone is unavailable/i)).toBeInTheDocument();
    expect(container.textContent).not.toMatch(/NaN|Infinity|undefined/);
  });

  it("draws a single full ring when only Active exists, and handles very large totals", () => {
    const { container } = render(<TodayWorkBody {...props} data={summary({ totalActiveMs: 5000 * 3_600_000, totalIdleMs: 0 })} />);
    expect(screen.getByTestId("today-work-total")).toHaveTextContent("5,000h");
    const segments = container.querySelectorAll("svg circle[stroke-dasharray]");
    expect(segments).toHaveLength(1);
  });

  it("keeps Sessions / First / Last Activity and the timezone note", () => {
    render(<TodayWorkBody {...props} firstActivityAt="2026-12-02T08:15:00.000Z" lastActivityAt="2026-12-02T11:15:00.000Z" data={summary({ sessions: 4 })} />);
    for (const label of ["Sessions", "First Activity", "Last Activity"]) expect(screen.getByText(label)).toBeInTheDocument();
    expect(screen.getByText("8:15 AM")).toBeInTheDocument();
    expect(screen.getByText(/Uses telemetry reporting timezone \(UTC\)/)).toBeInTheDocument();
  });
});

