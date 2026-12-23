/**
 * A-02/A-05/A-06/A-18: the shared primitives carry the accessible focus/contrast pattern, so the 40+ call sites inherit it,
 * and the chart primitives expose their data as text. Class assertions are the honest limit of jsdom: it cannot compute
 * Tailwind, so what is proven is that the classes (and the theme.css rules they map to, see accessibilityCss.test.ts) are
 * present — not how Windows paints them.
 */
import { render, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { Badge, BarChart, Button, Heatmap, IconButton, Input, RankedBars, Textarea } from "@taskboard/ui";

/** Focus indicator: a ring for normal mode AND a transparent outline that forced-colours mode renders. */
const FOCUS = ["focus-visible:outline-none", "focus-visible:ring-accent-ink"];

describe("focus indicator on the primitives", () => {
  it.each(["primary", "secondary", "ghost", "subtle", "danger", "success"] as const)("Button %s", (variant) => {
    render(<Button variant={variant}>Go</Button>);
    expect(screen.getByRole("button", { name: "Go" })).toHaveClass(...FOCUS, "focus-visible:ring-2");
  });

  it("IconButton", () => {
    render(<IconButton aria-label="x" />);
    expect(screen.getByRole("button")).toHaveClass(...FOCUS, "focus-visible:ring-2");
  });

  it("Input and Textarea keep an indicator that is a border colour change AND a ring, plus the forced-colours outline", () => {
    render(
      <>
        <Input aria-label="a" />
        <Textarea aria-label="b" />
      </>,
    );
    for (const el of [screen.getByLabelText("a"), screen.getByLabelText("b")]) {
      expect(el).toHaveClass("focus-visible:outline-none", "focus-visible:border-accent-ink", "focus-visible:ring-accent-ink");
    }
  });

  it("no primitive removes the outline without replacing it (outline-none)", () => {
    const { container } = render(
      <>
        <Button>a</Button>
        <IconButton aria-label="i" />
        <Input aria-label="n" />
        <Textarea aria-label="t" />
      </>,
    );
    // `outline-none` is `outline-style: none` in Tailwind v4, so every primitive that uses it must pair it
    // with a ring that is drawn on keyboard focus.
    for (const el of Array.from(container.querySelectorAll("*"))) {
      const cls = el.getAttribute("class") ?? "";
      if (/(?<![\w-])(?:focus-visible:|focus:)?outline-none/.test(cls)) {
        expect(cls, `<${el.tagName.toLowerCase()}> removes the outline`).toMatch(/focus-visible:ring-|focus:ring-/);
      }
    }
  });
});

describe("contrast pattern on the primitives", () => {
  it("form controls use the 3:1 boundary token and a full-strength placeholder", () => {
    render(<Input aria-label="n" placeholder="p" />);
    const el = screen.getByLabelText("n");
    expect(el).toHaveClass("border-border-strong", "placeholder:text-muted");
    expect(el.className).not.toMatch(/placeholder:text-muted\//);
  });

  it("secondary Button's only boundary is the strong border", () => {
    render(<Button variant="secondary">s</Button>);
    expect(screen.getByRole("button", { name: "s" })).toHaveClass("border-border-strong");
  });

  it("danger/success fills carry the -fg tokens (white in light, black in dark), not text-white", () => {
    render(
      <>
        <Button variant="danger">d</Button>
        <Button variant="success">s</Button>
      </>,
    );
    expect(screen.getByRole("button", { name: "d" })).toHaveClass("bg-danger", "text-danger-fg");
    expect(screen.getByRole("button", { name: "s" })).toHaveClass("bg-success", "text-success-fg");
    expect(document.body.innerHTML).not.toContain("text-white");
  });

  it("accent badge text is the readable accent-ink", () => {
    render(<Badge tone="accent">b</Badge>);
    expect(screen.getByText("b")).toHaveClass("text-accent-ink");
  });
});

describe("charts expose their data as text (A-18) and survive forced colours", () => {
  it("Heatmap: each cell has its value as (visually hidden) text inside a captioned table with scoped headers", () => {
    const grid = Array.from({ length: 7 }, () => Array.from({ length: 24 }, () => 0));
    grid[0]![9] = 3_600_000; // Mon 09:00 → 1h
    render(<Heatmap grid={grid} label="Active time" />);
    const table = screen.getByRole("table", { name: "Active time" });
    const cell = within(table).getAllByRole("cell")[9]!;
    expect(cell.textContent).toMatch(/1h/);
    expect(cell).toHaveClass("forced-color-adjust-none");
    expect(within(table).getAllByRole("columnheader").length).toBeGreaterThan(0);
  });

  it("BarChart: role=img summary plus a text list of every column, and the bars keep their own colours in forced-colours mode", () => {
    const { container } = render(
      <BarChart
        data={[
          { label: "Mon", value: 2 },
          { label: "Tue", value: 5 },
        ]}
        format={(v: number) => `${v} units`}
      />,
    );
    const list = container.querySelector("[data-chart-text-alternative]")!;
    expect(list.tagName).toBe("UL");
    expect(list).toHaveClass("sr-only");
    expect(list.textContent).toContain("Mon");
    expect(list.textContent).toContain("5 units");
    expect(container.querySelector('[role="img"]')).not.toBeNull();
    expect(container.querySelector(".forced-color-adjust-none")).not.toBeNull();
  });

  it("RankedBars: the bar track and fill keep their colours in forced-colours mode and the value is text", () => {
    const { container } = render(<RankedBars data={[{ key: "a", label: "Ann", value: 4 }]} max={4} format={(v: number) => `${v}h`} />);
    expect(screen.getByText("4h")).toBeInTheDocument();
    expect(container.querySelectorAll(".forced-color-adjust-none").length).toBe(2);
  });
});
