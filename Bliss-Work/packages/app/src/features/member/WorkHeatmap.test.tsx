import { render, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { ActivityDaySlots } from "@taskboard/shared";
import fixture from "./__fixtures__/memberWeekSlots.json";
import { WorkHeatmap } from "./MemberAnalyticsCharts";

const days = fixture.dailySlots as ActivityDaySlots[];
const cells = () => screen.getAllByRole("cell");

describe("WorkHeatmap", () => {
  it("draws 20 half-hour columns for 09:00–19:00 on each of 7 weekdays", () => {
    render(<WorkHeatmap slots={days} timeZone="Asia/Kolkata" />);
    expect(cells()).toHaveLength(7 * 20);
    const rows = screen.getAllByRole("row");
    expect(rows).toHaveLength(7);
    for (const row of rows) expect(within(row).getAllByRole("cell")).toHaveLength(20);
  });

  it("labels hours readably and gives every cell an accessible half-hour range", () => {
    render(<WorkHeatmap slots={days} timeZone="Asia/Kolkata" />);
    const headers = screen.getAllByRole("columnheader").map((h) => h.textContent);
    expect(headers).toEqual(["9 AM", "10 AM", "11 AM", "12 PM", "1 PM", "2 PM", "3 PM", "4 PM", "5 PM", "6 PM"]);
    const first = cells()[0]!;
    expect(first.getAttribute("aria-label")).toMatch(/^Mon 9:00\s?AM–9:30\s?AM: /);
    expect(cells()[19]!.getAttribute("aria-label")).toMatch(/6:30\s?PM–7:00\s?PM/);
  });

  it("shows the viewer's zone and, for the affected member in IST, no outside-hours claim", () => {
    render(<WorkHeatmap slots={days} timeZone="Asia/Kolkata" />);
    expect(screen.getByText("Times shown in Asia/Kolkata")).toBeInTheDocument();
    expect(screen.queryByText(/more active outside these hours/)).toBeNull();
  });

  it("puts the afternoon under afternoon labels: Tuesday 4 PM–5 PM is busy in IST", () => {
    render(<WorkHeatmap slots={days} timeZone="Asia/Kolkata" />);
    const tuesday = within(screen.getAllByRole("row")[1]!).getAllByRole("cell");
    // 16:00–17:00 IST = columns 14 and 15 of the window (09:00 + 7h); Tuesday starts at about 09:39 IST
    const amount = (el: HTMLElement) => el.getAttribute("aria-label")!.split(": ")[1];
    expect(tuesday[14]!.getAttribute("aria-label")).toMatch(/Tue 4:00\s?PM–4:30\s?PM/);
    expect(amount(tuesday[14]!)).not.toBe(amount(tuesday[0]!)); // 4 PM has activity, 9 AM does not
    expect(amount(tuesday[15]!)).not.toBe(amount(tuesday[0]!));
  });

  it("the same data for a UTC viewer reports the hours before 09:00 UTC as outside, from the same grid", () => {
    render(<WorkHeatmap slots={days} timeZone="UTC" />);
    expect(screen.getByText(/more active outside these hours/)).toBeInTheDocument();
    expect(screen.getByText("Times shown in UTC")).toBeInTheDocument();
  });

  it("says plainly when nothing was measured in half-hours, and draws no grid", () => {
    const legacy: ActivityDaySlots[] = [{ date: "2026-11-30", startsAt: "2026-11-30T00:00:00.000Z", activeSlots: null, measurement: "legacy" }];
    render(<WorkHeatmap slots={legacy} timeZone="UTC" />);
    expect(screen.getByRole("status").textContent).toMatch(/Half-hour activity wasn't measured/);
    expect(screen.queryAllByRole("cell")).toHaveLength(0);
  });

  it("names the days it could not draw instead of filling them in", () => {
    const mixed: ActivityDaySlots[] = [
      { date: "2026-11-29", startsAt: "2026-11-29T00:00:00.000Z", activeSlots: null, measurement: "legacy" },
      ...days,
    ];
    render(<WorkHeatmap slots={mixed} timeZone="Asia/Kolkata" />);
    expect(screen.getByText("1 day without half-hour data is not shown")).toBeInTheDocument();
  });

  it("honours a different working window (named setting, not a literal)", () => {
    render(<WorkHeatmap slots={days} timeZone="Asia/Kolkata" window={{ startMinute: 10 * 60, endMinute: 12 * 60 }} />);
    expect(cells()).toHaveLength(7 * 4);
    expect(screen.getByText(/more active outside these hours/)).toBeInTheDocument();
  });
});
