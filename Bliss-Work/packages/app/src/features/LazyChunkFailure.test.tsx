import { describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";

/**
 * Emoji picker and browser stickies became lazy chunks. A static import cannot fail to load; a lazy one can
 * (a tab left open across a deploy asks for a chunk hash that no longer exists). The failure has to stay
 * where it happens instead of reaching the app-wide boundary and blanking the page.
 */
vi.mock("./EmojiPickerImpl", () => {
  throw new Error("Failed to fetch dynamically imported module");
});
vi.mock("./BrowserStickies", () => {
  throw new Error("Failed to fetch dynamically imported module");
});
vi.mock("@taskboard/ui", async (orig) => ({ ...(await orig<object>()), useTheme: () => ({ isDark: false }) }));
vi.mock("../lib/runtime", () => ({ useRuntime: () => ({ config: {} }) }));
vi.mock("../store/session", () => ({
  useSession: (sel: (s: { status: string }) => unknown) => sel({ status: "authed" }),
}));
vi.spyOn(console, "error").mockImplementation(() => {});

import { EmojiGrid } from "./EmojiPicker";
import { BrowserStickiesGate } from "./BrowserStickiesGate";

describe("lazy chunk failure stays local", () => {
  it("a failed emoji-picker chunk does not take its surroundings down", async () => {
    render(
      <div>
        <span>composer</span>
        <EmojiGrid onPick={() => {}} />
      </div>,
    );
    expect(screen.getByText("composer")).toBeInTheDocument();
    // the failed load settles asynchronously: wait for the boundary's quiet fallback to replace the busy
    // placeholder, then check the sibling is still on screen
    await waitFor(() => expect(document.querySelector('[aria-hidden="true"]')).not.toBeNull(), { timeout: 3000 });
    expect(document.querySelector('[aria-busy="true"]')).toBeNull();
    expect(screen.getByText("composer")).toBeInTheDocument();
  });

  it("a failed stickies chunk does not take the app down", async () => {
    render(
      <MemoryRouter initialEntries={["/app/tasks"]}>
        <span>app content</span>
        <BrowserStickiesGate />
      </MemoryRouter>,
    );
    // give the rejected import time to settle and reach (or not reach) a boundary
    await new Promise((r) => setTimeout(r, 300));
    expect(screen.getByText("app content")).toBeInTheDocument();
  });
});
