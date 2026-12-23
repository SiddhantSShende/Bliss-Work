/** A-14 / WCAG 2.4.1: the skip link is the first Tab stop, hidden until focused, and lands focus on <main>. */
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import { MAIN_LANDMARK_ID, SkipToMain } from "./SkipToMain";

describe("SkipToMain", () => {
  it("is the first tab stop, off-screen until focused, and moves focus to the main landmark", async () => {
    render(
      <>
        <SkipToMain />
        <nav>
          <button>rail</button>
        </nav>
        <main id={MAIN_LANDMARK_ID} tabIndex={-1}>
          <button>content</button>
        </main>
      </>,
    );
    await userEvent.tab();
    const skip = screen.getByRole("button", { name: "Skip to main content" });
    expect(skip).toHaveFocus();
    expect(skip).toHaveClass("sr-only", "focus-visible:not-sr-only");
    await userEvent.keyboard("{Enter}");
    expect(screen.getByRole("main")).toHaveFocus();
    await userEvent.tab();
    expect(screen.getByRole("button", { name: "content" })).toHaveFocus();
  });
});
