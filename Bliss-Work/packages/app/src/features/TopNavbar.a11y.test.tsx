/** A-14: the bell's accessible name includes the unread count, and the visual badge is not announced a second time. */
import { render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { describe, expect, it, vi } from "vitest";
import { TopNavbar } from "./TopNavbar";

vi.mock("../lib/runtime", () => ({ useRuntime: () => ({ api: {}, config: { kind: "web" } }) }));
vi.mock("./OrgSwitcher", () => ({ OrgSwitcher: () => <div>org-switcher</div> }));
vi.mock("./ProfileMenu", () => ({ ProfileMenu: () => <div>profile-menu</div> }));
vi.mock("../i18n/LanguageSwitcher", () => ({ LanguageSwitcher: () => <div>language-switcher</div> }));

const bar = (unread: number) =>
  render(
    <MemoryRouter>
      <TopNavbar unread={unread} onOpenNotifs={vi.fn()} onOpenDrawer={vi.fn()} />
    </MemoryRouter>,
  );

describe("notification bell name", () => {
  it("is plain 'Notifications' with nothing unread", () => {
    bar(0);
    expect(screen.getByRole("button", { name: "Notifications" })).toBeInTheDocument();
  });

  it("carries the unread count when there is some, and the badge number is hidden from assistive tech", () => {
    bar(7);
    const bell = screen.getByRole("button", { name: "Notifications, 7 unread" });
    const badge = Array.from(bell.parentElement!.querySelectorAll("span")).find((s) => s.textContent === "7");
    expect(badge).toBeDefined();
    expect(badge).toHaveAttribute("aria-hidden", "true");
  });
});
