import { beforeEach, describe, expect, it } from "vitest";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { ActivityNotice } from "./ActivityNotice";

beforeEach(() => localStorage.clear());
const mount = () =>
  render(
    <MemoryRouter>
      <ActivityNotice />
    </MemoryRouter>,
  );

describe("ActivityNotice", () => {
  it("names the application and idle capture (MSA-07), says it applies when the workspace has tracking switched on, and links to the record", () => {
    mount();
    const text = screen.getByText(/your activity in BlissWork is recorded/i).textContent!;
    expect(text).toMatch(/name of the application in front/i);
    expect(text).toMatch(/idle/i);
    expect(text).toMatch(/workspace has activity tracking switched on/i);
    expect(screen.getByRole("link", { name: "See what's recorded" })).toHaveAttribute("href", "/app/settings/activity");
  });

  it("is dismissible, and the dismissal sticks", async () => {
    const user = userEvent.setup();
    const { unmount } = mount();
    await user.click(screen.getByRole("button", { name: "Dismiss" }));
    expect(screen.queryByRole("link", { name: "See what's recorded" })).not.toBeInTheDocument();
    unmount();
    mount();
    expect(screen.queryByRole("link", { name: "See what's recorded" })).not.toBeInTheDocument();
  });

  it("is shown again to someone who dismissed the earlier, shorter wording", () => {
    localStorage.setItem("tb:activity-notice-seen", "1");
    mount();
    expect(screen.getByRole("link", { name: "See what's recorded" })).toBeInTheDocument();
  });
});
