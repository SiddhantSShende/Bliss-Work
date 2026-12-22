/**
 * WorkspaceOverview: open to every authenticated member now (authorization
 * lives server-side — see tasks_analytics.workspace_overview — scoping a
 * non-admin's rows to their own tasks rather than hiding the panel), loading/
 * error/empty states, and that the range tabs / project filter actually
 * refetch with new query params rather than being decorative. The dashboard
 * is project-wise — see ProjectPerformanceList — not channel-wise.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { ProjectDTO, type WorkspaceOverviewDTO } from "@taskboard/shared";
import { useSession } from "../store/session";

const h = vi.hoisted(() => ({ projects: vi.fn(), workspaceAnalyticsOverview: vi.fn(), directory: vi.fn(), usersByIds: vi.fn() }));
// useUserLabels(ids) looks the named people up with `GET /auth/users?ids=` (no gateway configured in this
// harness) instead of downloading the whole directory, so the fake answers from the same fixture the test
// already sets on `directory`, narrowed to the ids asked for — the real endpoint's contract.
h.usersByIds.mockImplementation(async (ids: string[]) =>
  ((await h.directory()) as { id: string }[] | undefined ?? []).filter((u) => ids.includes(u.id)),
);

vi.mock("../lib/runtime", () => ({ useRuntime: () => ({ api: h, config: {} }) }));

import { WorkspaceOverview } from "./WorkspaceOverview";

const PROJECT_ID = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const PROJECT = ProjectDTO.parse({
  id: PROJECT_ID,
  name: "Design",
  channelId: "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
  status: "ACTIVE",
  canComplete: false,
});

function kpi(value: number, previousValue: number, sparkline: number[]) {
  return {
    value,
    previousValue,
    deltaPct: previousValue ? ((value - previousValue) / previousValue) * 100 : null,
    sparkline,
  };
}

const OVERVIEW: WorkspaceOverviewDTO = {
  statusBreakdown: { sent: 1, acknowledged: 0, completed: 2, ignored: 0, left: 0, missed: 1 },
  completion: {
    totalAssignments: 4,
    completedAssignments: 2,
    assignmentCompletionRate: 50,
    totalUniqueTasks: 4,
    completedUniqueTasks: 2,
    abandonedUniqueTasks: 0,
    remainingUniqueTasks: 2,
    uniqueTaskCompletionRate: 50,
    ignoredUniqueTasks: 0,
    workCompletionRate: 50,
  },
  overdueUniqueTasks: 1,
  inProgressUniqueTasks: 1,
  workload: [
    { assigneeId: "u1", assigneeUsername: "alice", assignedCount: 3, completedCount: 2, ignoredCount: 0, inProgressCount: 1, completionRate: 66.7, resolutionRate: 66.7 },
  ],
  projectPerformance: [
    { projectId: PROJECT_ID, name: "Design", totalUniqueTasks: 4, completedUniqueTasks: 2, ignoredUniqueTasks: 0, remainingUniqueTasks: 0, completionRate: 50, workCompletionRate: 50, trendPct: 10 },
  ],
  dailyActivity: [
    { day: "2026-10-01", tasksCreated: 2, tasksCompleted: 1, tasksIgnored: 0 },
    { day: "2026-10-02", tasksCreated: 2, tasksCompleted: 1, tasksIgnored: 0 },
  ],
  kpis: {
    totalTasks: kpi(4, 3, [2, 2]),
    completed: kpi(2, 2, [1, 1]),
    inProgress: kpi(1, 0, [1, 0]),
    overdue: kpi(1, 2, [0, 1]),
  },
  statusFlow: [
    { day: "2026-10-01", sent: 1, acknowledged: 0, completed: 1, missed: 0, ignored: 0, left: 0 },
    { day: "2026-10-02", sent: 0, acknowledged: 0, completed: 1, missed: 1, ignored: 0, left: 0 },
  ],
  rangeFrom: "2026-10-01",
  rangeTo: "2026-10-02",
};

const EMPTY_OVERVIEW: WorkspaceOverviewDTO = {
  ...OVERVIEW,
  completion: { ...OVERVIEW.completion, totalUniqueTasks: 0, completedUniqueTasks: 0, remainingUniqueTasks: 0 },
  overdueUniqueTasks: 0,
  inProgressUniqueTasks: 0,
  workload: [],
  projectPerformance: [],
  dailyActivity: [],
  kpis: {
    totalTasks: kpi(0, 0, []),
    completed: kpi(0, 0, []),
    inProgress: kpi(0, 0, []),
    overdue: kpi(0, 0, []),
  },
  statusFlow: [],
};

function mount() {
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={queryClient}>
      <WorkspaceOverview />
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  useSession.setState({ status: "authed" } as never);
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  vi.unstubAllGlobals();
});

describe("WorkspaceOverview", () => {
  it("fetches and shows KPI totals — no client-side role gate", async () => {
    h.projects.mockResolvedValue([PROJECT]);
    h.workspaceAnalyticsOverview.mockResolvedValue(OVERVIEW);
    h.directory.mockResolvedValue([]);
    mount();

    const totalLabel = await screen.findByText("Total Tasks");
    const kpiGrid = totalLabel.closest(".grid");
    expect(kpiGrid).not.toBeNull();
    const kpiScope = within(kpiGrid as HTMLElement);
    expect(kpiScope.getByText("Total Tasks").parentElement).toHaveTextContent("4");
    expect(kpiScope.getByText("Completed").parentElement).toHaveTextContent("2");
    expect(kpiScope.getByText("In Progress").parentElement).toHaveTextContent("1");
    expect(kpiScope.getByText("Overdue").parentElement).toHaveTextContent("1");
  });

  it("places each KPI sparkline beside its text on wide layouts", async () => {
    h.projects.mockResolvedValue([]);
    h.workspaceAnalyticsOverview.mockResolvedValue(OVERVIEW);
    h.directory.mockResolvedValue([]);
    mount();

    const label = await screen.findByText("Total Tasks");
    const content = label.parentElement?.parentElement;
    expect(content).toHaveClass("flex", "flex-col", "lg:flex-row");
    expect(content?.querySelector("svg")).toHaveClass("m-0", "shrink-0");
  });

  it("keeps the status donut beside a vertically aligned legend and reuses its colors in status flow", async () => {
    h.projects.mockResolvedValue([]);
    h.workspaceAnalyticsOverview.mockResolvedValue(OVERVIEW);
    h.directory.mockResolvedValue([]);
    mount();

    const statusTitle = await screen.findByText("Status Distribution");
    const statusCard = statusTitle.parentElement;
    const layout = statusCard?.querySelector("h3 + div");
    const donut = layout?.querySelector("svg");
    const legend = layout?.querySelector("dl");
    expect(layout).toHaveClass("flex", "items-center");
    expect(donut).toHaveClass("aspect-square", "shrink-0");
    expect(legend).toHaveClass("flex-col");

    const legendColors = new Set(
      Array.from(legend?.querySelectorAll("dt > span:first-child") ?? []).map(
        (marker) => (marker as HTMLElement).style.background,
      ),
    );
    const donutColors = Array.from(donut?.querySelectorAll("circle[stroke-dasharray]") ?? []).map(
      (segment) => segment.getAttribute("stroke"),
    );
    for (const color of donutColors) expect(legendColors).toContain(color);

    const flowCard = screen.getByText("Status Flow").parentElement;
    const flowColors = Array.from(flowCard?.querySelectorAll("rect") ?? []).map((segment) =>
      segment.getAttribute("fill"),
    );
    for (const color of flowColors) expect(legendColors).toContain(color);
  });

  it("colors workload points by quadrant and shows the horizontal and vertical divisions", async () => {
    h.projects.mockResolvedValue([]);
    h.workspaceAnalyticsOverview.mockResolvedValue({
      ...OVERVIEW,
      workload: [
        { assigneeId: "low-high", assigneeUsername: "one", assignedCount: 1, completedCount: 1, ignoredCount: 0, inProgressCount: 0, completionRate: 80, resolutionRate: 80 },
        { assigneeId: "low-low", assigneeUsername: "two", assignedCount: 2, completedCount: 0, ignoredCount: 0, inProgressCount: 2, completionRate: 20, resolutionRate: 20 },
        { assigneeId: "high-high", assigneeUsername: "three", assignedCount: 4, completedCount: 3, ignoredCount: 0, inProgressCount: 1, completionRate: 80, resolutionRate: 80 },
        { assigneeId: "high-low", assigneeUsername: "four", assignedCount: 5, completedCount: 1, ignoredCount: 0, inProgressCount: 4, completionRate: 20, resolutionRate: 20 },
      ],
    });
    h.directory.mockResolvedValue([]);
    mount();

    const chart = await screen.findByRole("img", {
      name: "Each point is one person: assigned workload against their completion rate.",
    });
    const pointColors = Array.from(chart.querySelectorAll("circle")).map((point) => point.getAttribute("fill"));
    expect(new Set(pointColors)).toEqual(
      new Set([
        "var(--color-scatter-low-high)",
        "var(--color-scatter-low-low)",
        "var(--color-scatter-high-high)",
        "var(--color-scatter-high-low)",
      ]),
    );
    expect(chart.querySelectorAll("rect")).toHaveLength(4);
    expect(chart.querySelectorAll("line[stroke-dasharray]")).toHaveLength(2);
    expect(screen.getByText("High efficiency / Low load")).toBeInTheDocument();
    expect(screen.getByText("High efficiency / High load")).toBeInTheDocument();
    expect(screen.getByText("Low efficiency / Low load")).toBeInTheDocument();
    expect(screen.getByText("Low efficiency / High load")).toBeInTheDocument();
  });

  it("scales the scatter's viewBox to its plot box's height (uniformly) as the card grows or shrinks", async () => {
    let fire: ((rect: { width: number; height: number }) => void) | undefined;
    vi.stubGlobal(
      "ResizeObserver",
      class {
        constructor(cb: (entries: unknown[]) => void) {
          fire = (contentRect) => cb([{ contentRect }]);
        }
        observe() {}
        disconnect() {}
      },
    );
    h.projects.mockResolvedValue([]);
    h.workspaceAnalyticsOverview.mockResolvedValue({
      ...OVERVIEW,
      workload: [
        { assigneeId: "a", assigneeUsername: "a", assignedCount: 4, completedCount: 3, ignoredCount: 0, inProgressCount: 1, completionRate: 80, resolutionRate: 80 },
      ],
    });
    h.directory.mockResolvedValue([]);
    mount();
    const chart = await screen.findByRole("img", {
      name: "Each point is one person: assigned workload against their completion rate.",
    });
    const view = () => chart.getAttribute("viewBox");
    expect(view()).toBe("0 0 480 230"); // before any measurement: the original aspect ratio

    act(() => fire?.({ width: 240, height: 200 })); // 240px wide, 200px tall -> 480 x 400 logical
    expect(view()).toBe("0 0 480 400");
    act(() => fire?.({ width: 240, height: 50 })); // never flatter than the natural ratio
    expect(view()).toBe("0 0 480 230");
    act(() => fire?.({ width: 240, height: 2000 })); // and capped at 1:1
    expect(view()).toBe("0 0 480 480");
    // Same data and thresholds regardless of height: still one point, 4 quadrants, 2 dividers.
    expect(chart.querySelectorAll("circle")).toHaveLength(1);
    expect(chart.querySelectorAll("line[stroke-dasharray]")).toHaveLength(2);
  });

  it("shows project names from the project performance ranking", async () => {
    h.projects.mockResolvedValue([PROJECT]);
    h.workspaceAnalyticsOverview.mockResolvedValue(OVERVIEW);
    h.directory.mockResolvedValue([]);
    mount();

    const projectSection = (await screen.findByText("Project Performance")).closest("div");
    expect(within(projectSection as HTMLElement).getByText("Design")).toBeInTheDocument();
  });

  it("shows the empty state when there are no tasks in range", async () => {
    h.projects.mockResolvedValue([]);
    h.workspaceAnalyticsOverview.mockResolvedValue(EMPTY_OVERVIEW);
    h.directory.mockResolvedValue([]);
    mount();

    expect(await screen.findByText("No activity yet")).toBeInTheDocument();
  });

  it("shows a retry control on error", async () => {
    h.projects.mockResolvedValue([]);
    h.workspaceAnalyticsOverview.mockRejectedValue(new Error("boom"));
    h.directory.mockResolvedValue([]);
    mount();

    expect(await screen.findByText("Couldn't load the overview")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Try again" })).toBeInTheDocument();
  });

  it("refetches with a new date range when a range tab is clicked", async () => {
    h.projects.mockResolvedValue([]);
    h.workspaceAnalyticsOverview.mockResolvedValue(OVERVIEW);
    h.directory.mockResolvedValue([]);
    mount();
    await waitFor(() => expect(h.workspaceAnalyticsOverview).toHaveBeenCalledTimes(1));
    const firstCall = h.workspaceAnalyticsOverview.mock.calls[0]?.[0];

    await userEvent.click(screen.getByRole("tab", { name: /last 7 days/i }));

    await waitFor(() => expect(h.workspaceAnalyticsOverview).toHaveBeenCalledTimes(2));
    const secondCall = h.workspaceAnalyticsOverview.mock.calls[1]?.[0];
    expect(secondCall.from).not.toBe(firstCall.from);
  });

  it("offers an All time tab that asks the server for the whole history", async () => {
    h.projects.mockResolvedValue([]);
    h.workspaceAnalyticsOverview.mockResolvedValue(OVERVIEW);
    h.directory.mockResolvedValue([]);
    mount();
    await waitFor(() => expect(h.workspaceAnalyticsOverview).toHaveBeenCalledTimes(1));
    expect(h.workspaceAnalyticsOverview.mock.calls[0]?.[0].allTime).toBe(false);

    await userEvent.click(screen.getByRole("tab", { name: /all time/i }));

    await waitFor(() => expect(h.workspaceAnalyticsOverview).toHaveBeenCalledTimes(2));
    const call = h.workspaceAnalyticsOverview.mock.calls[1]?.[0];
    expect(call.allTime).toBe(true);
    expect(call.from).toBe(""); // never a hardcoded historical date
  });

  it("keeps the selected project when the range changes to All time", async () => {
    h.projects.mockResolvedValue([PROJECT]);
    h.workspaceAnalyticsOverview.mockResolvedValue(OVERVIEW);
    h.directory.mockResolvedValue([]);
    mount();
    await screen.findByRole("option", { name: "Design" });
    await userEvent.selectOptions(screen.getByRole("combobox"), PROJECT_ID);
    await userEvent.click(screen.getByRole("tab", { name: /all time/i }));

    await waitFor(() =>
      expect(h.workspaceAnalyticsOverview).toHaveBeenLastCalledWith(
        expect.objectContaining({ projectId: PROJECT_ID, allTime: true }),
      ),
    );
  });

  it("still lists incomplete projects when the window itself has no tasks", async () => {
    h.projects.mockResolvedValue([PROJECT]);
    h.workspaceAnalyticsOverview.mockResolvedValue({
      ...EMPTY_OVERVIEW,
      projectPerformance: [
        { projectId: PROJECT_ID, name: "Old but unfinished", totalUniqueTasks: 2, completedUniqueTasks: 1, ignoredUniqueTasks: 0, remainingUniqueTasks: 0, completionRate: 50, workCompletionRate: 50, trendPct: null },
      ],
    });
    h.directory.mockResolvedValue([]);
    mount();

    expect(await screen.findByText("Old but unfinished")).toBeInTheDocument();
    expect(screen.queryByText("No activity yet")).not.toBeInTheDocument();
  });

  it("renders every project it is given (no 10-row cap) inside an internal scroll area", async () => {
    h.projects.mockResolvedValue([]);
    h.workspaceAnalyticsOverview.mockResolvedValue({
      ...OVERVIEW,
      projectPerformance: Array.from({ length: 37 }, (_, i) => ({
        projectId: `00000000-0000-4000-8000-${String(i).padStart(12, "0")}`,
        name: `Project ${i + 1}`,
        totalUniqueTasks: 40 - i,
        completedUniqueTasks: 1,
        completionRate: 10,
        trendPct: null,
      })),
    });
    h.directory.mockResolvedValue([]);
    mount();

    expect(await screen.findByText("Project 37")).toBeInTheDocument();
    const list = screen.getByText("Project 1").closest("ul");
    expect(list?.querySelectorAll("li")).toHaveLength(37);
    expect(list).toHaveClass("overflow-y-auto", "overscroll-contain");
  });

  it("refetches scoped to one project when the project filter changes", async () => {
    h.projects.mockResolvedValue([PROJECT]);
    h.workspaceAnalyticsOverview.mockResolvedValue(OVERVIEW);
    h.directory.mockResolvedValue([]);
    mount();
    await waitFor(() => expect(h.workspaceAnalyticsOverview).toHaveBeenCalledTimes(1));

    await userEvent.selectOptions(await screen.findByRole("combobox"), PROJECT_ID);

    await waitFor(() =>
      expect(h.workspaceAnalyticsOverview).toHaveBeenLastCalledWith(
        expect.objectContaining({ projectId: PROJECT_ID }),
      ),
    );
  });

  it("shows the person's directory display name, not their raw username", async () => {
    h.projects.mockResolvedValue([]);
    h.workspaceAnalyticsOverview.mockResolvedValue(OVERVIEW);
    h.directory.mockResolvedValue([
      { id: "u1", username: "alice", displayName: "Alice Okafor", email: "alice@example.com" },
      { id: "u9", username: "zed", displayName: "Zed Unrelated", email: "z@example.com" },
    ]);
    mount();

    const workloadSection = (await screen.findByText("Person Workload")).closest("div");
    // The lookup needs the report's assignee ids, so the name lands one request after the table does.
    expect(await within(workloadSection as HTMLElement).findByText("Alice Okafor")).toBeInTheDocument();
    expect(within(workloadSection as HTMLElement).queryByText("alice")).not.toBeInTheDocument();
    // Scoped, not a directory download: only the people this screen names were asked for — never the unrelated
    // member the fixture also holds (u9), who would have appeared had the whole directory been read.
    const asked = h.usersByIds.mock.calls.flat(2);
    expect(asked).toEqual(expect.arrayContaining(["u1"]));
    expect(asked).not.toContain("u9");
    expect(screen.queryByText("Zed Unrelated")).not.toBeInTheDocument();
  });

  it("falls back to the DTO's username when the directory has no entry for that person", async () => {
    h.projects.mockResolvedValue([]);
    h.workspaceAnalyticsOverview.mockResolvedValue(OVERVIEW);
    h.directory.mockResolvedValue([]);
    mount();

    const workloadSection = (await screen.findByText("Person Workload")).closest("div");
    expect(within(workloadSection as HTMLElement).getByText("alice")).toBeInTheDocument();
  });
});

describe("WorkspaceOverview — lifecycle accounting (completed vs ignored)", () => {
  // 10 tasks: 5 completed, 3 ignored, 2 still active — the brief's example, as the server would report it.
  const LIFECYCLE: WorkspaceOverviewDTO = {
    ...OVERVIEW,
    completion: {
      ...OVERVIEW.completion,
      totalUniqueTasks: 10,
      completedUniqueTasks: 5,
      ignoredUniqueTasks: 3,
      remainingUniqueTasks: 2,
      uniqueTaskCompletionRate: 80,
      workCompletionRate: 50,
    },
    statusBreakdown: { sent: 1, acknowledged: 1, completed: 5, ignored: 3, left: 0, missed: 0 },
    workload: [
      { assigneeId: "u1", assigneeUsername: "alice", assignedCount: 10, completedCount: 5, ignoredCount: 3, inProgressCount: 2, completionRate: 50, resolutionRate: 80 },
    ],
    projectPerformance: [
      {
        projectId: PROJECT_ID,
        name: "Design",
        totalUniqueTasks: 10,
        completedUniqueTasks: 5,
        ignoredUniqueTasks: 3,
        remainingUniqueTasks: 2,
        completionRate: 80,
        workCompletionRate: 50,
        trendPct: null,
      },
    ],
    dailyActivity: [
      { day: "2026-10-01", tasksCreated: 4, tasksCompleted: 2, tasksIgnored: 1 },
      { day: "2026-10-02", tasksCreated: 1, tasksCompleted: 3, tasksIgnored: 2 },
    ],
    statusFlow: [{ day: "2026-10-01", sent: 4, acknowledged: 1, completed: 2, missed: 0, ignored: 3, left: 0 }],
  };

  async function show(overview: WorkspaceOverviewDTO) {
    h.projects.mockResolvedValue([PROJECT]);
    h.workspaceAnalyticsOverview.mockResolvedValue(overview);
    h.directory.mockResolvedValue([]);
    mount();
    return screen.findByText("Project Performance");
  }

  it("Project Performance shows lifecycle completion with completed, ignored and remaining kept apart", async () => {
    const title = await show(LIFECYCLE);
    const card = title.parentElement as HTMLElement;
    // 5 completed + 3 ignored = 8 closed of 10 → 80% (not 5/10 = 50%).
    expect(within(card).getByText("8/10 (80%)")).toBeInTheDocument();
    expect(within(card).getByText("5 completed · 3 ignored · 2 remaining")).toBeInTheDocument();
    // One purple fill sized by the backend lifecycle rate (80%), not a two-segment grey/ink split.
    const fills = card.querySelectorAll<HTMLElement>("li [role=progressbar] > div");
    expect(fills).toHaveLength(1);
    expect(fills[0]!.style.width).toBe("80%");
    expect(fills[0]!.style.background).toContain("--color-chart-ink");
  });

  // Progress-bar regression matrix: bar width follows the server's completionRate; the breakdown stays visible beneath it.
  it.each([
    { c: 2, i: 0, r: 1, total: 3, rate: 66.666, width: "66.666%", label: "67%", text: "2/3 (67%)", br: "2 completed · 0 ignored · 1 remaining" },
    { c: 0, i: 2, r: 0, total: 2, rate: 100, width: "100%", label: "100%", text: "2/2 (100%)", br: "0 completed · 2 ignored · 0 remaining" },
    { c: 1, i: 1, r: 2, total: 4, rate: 50, width: "50%", label: "50%", text: "2/4 (50%)", br: "1 completed · 1 ignored · 2 remaining" },
    { c: 0, i: 0, r: 1, total: 1, rate: 0, width: "0%", label: "0%", text: "0/1 (0%)", br: "0 completed · 0 ignored · 1 remaining" },
    { c: 5, i: 2, r: 3, total: 10, rate: 70, width: "70%", label: "70%", text: "7/10 (70%)", br: "5 completed · 2 ignored · 3 remaining" },
  ])("progress bar shows $label for $br", async ({ c, i, r, total, rate, width, label, text, br }) => {
    const dto: WorkspaceOverviewDTO = {
      ...LIFECYCLE,
      projectPerformance: [
        { ...LIFECYCLE.projectPerformance[0]!, totalUniqueTasks: total, completedUniqueTasks: c, ignoredUniqueTasks: i, remainingUniqueTasks: r, completionRate: rate },
      ],
    };
    const title = await show(dto);
    const card = title.parentElement as HTMLElement;
    const bar = card.querySelector<HTMLElement>("li [role=progressbar]")!;
    expect(bar.getAttribute("aria-valuenow")).toBe(String(Math.round(rate)));
    expect((bar.firstElementChild as HTMLElement).style.width).toBe(width);
    expect(within(card).getByText(text)).toBeInTheDocument();
    expect(within(card).getByText(br)).toBeInTheDocument();
    expect(text).toContain(label);
  });

  it("an ignored task reassigned back to active work drops the project to 70% and the ignored count to 2", async () => {
    const reassigned: WorkspaceOverviewDTO = {
      ...LIFECYCLE,
      projectPerformance: [
        { ...LIFECYCLE.projectPerformance[0]!, ignoredUniqueTasks: 2, remainingUniqueTasks: 3, completionRate: 70 },
      ],
    };
    const title = await show(reassigned);
    const card = title.parentElement as HTMLElement;
    expect(within(card).getByText("7/10 (70%)")).toBeInTheDocument();
    expect(within(card).getByText("5 completed · 2 ignored · 3 remaining")).toBeInTheDocument();
  });

  it("Person Workload has its own Ignored column; completed work is never inflated by ignored work", async () => {
    await show(LIFECYCLE);
    const table = screen.getByRole("table");
    const headers = within(table).getAllByRole("columnheader").map((c) => c.textContent);
    // Exactly five columns — the Progress column was removed; "In progress" must remain.
    expect(headers).toEqual(["Person", "Assigned", "Completed", "Ignored", "In progress"]);
    const cells = within(within(table).getAllByRole("row")[1]!).getAllByRole("cell").map((c) => c.textContent);
    expect(cells).toHaveLength(5);
    expect(cells.slice(1, 5)).toEqual(["10", "5", "3", "2"]);
    // …and no per-row progress bar or its tooltip is rendered inside the table.
    expect(table.querySelector("[title*='resolved']")).toBeNull();
    expect(table.querySelector(".rounded-full, .rounded-bar")).toBeNull();
  });

  it("Workload vs Completion plots PRODUCTIVE completion (50%), not lifecycle closure (80%), and lists ignored work in the tooltip", async () => {
    await show(LIFECYCLE);
    const chart = screen.getByRole("img", { name: /assigned workload against their completion rate/i });
    const point = chart.querySelector("circle")!;
    expect(point.querySelector("title")!.textContent).toMatch(/Completed: 5, Ignored: 3, .*50%/);
  });

  it("Status Distribution keeps Ignored a separate category from Completed", async () => {
    await show(LIFECYCLE);
    const card = screen.getByText("Status Distribution").parentElement as HTMLElement;
    const legend = card.querySelector("dl") as HTMLElement;
    expect(within(legend).getByText("Completed").closest("div")).toHaveTextContent("5 (50%)");
    expect(within(legend).getByText("Ignored").closest("div")).toHaveTextContent("3 (30%)");
  });

  it("Activity Pulse draws Ignored as its own series and never folds it into Completed", async () => {
    await show(LIFECYCLE);
    const card = screen.getByText("Activity Pulse").parentElement as HTMLElement;
    const legend = card.querySelector("figcaption") as HTMLElement;
    expect(legend).toHaveTextContent("Created");
    expect(legend).toHaveTextContent("Completed");
    expect(legend).toHaveTextContent("Ignored");
    const paths = card.querySelectorAll("svg path");
    expect(paths).toHaveLength(3);
    expect(paths[2]!.getAttribute("stroke-dasharray")).toBe("4 3");
    expect(paths[1]!.getAttribute("stroke-dasharray")).toBeNull();
  });

  it("the Completed KPI counts completed tasks only", async () => {
    await show({ ...LIFECYCLE, kpis: { ...LIFECYCLE.kpis, completed: kpi(5, 4, [2, 3]) } });
    const kpiGrid = screen.getByText("Total Tasks").closest(".grid") as HTMLElement;
    expect(within(kpiGrid).getByText("Completed").parentElement).toHaveTextContent("5");
    expect(within(kpiGrid).queryByText("Ignored")).not.toBeInTheDocument(); // ignored work is not a KPI "completion"
  });
});

