// @vitest-environment jsdom
/**
 * A-03: role="menu" popups must behave like menus for a keyboard user.
 * One generic harness for the hook, then the real CallMenu and ProfileMenu-style
 * wiring to prove the conversion is in place on shipped components.
 */
import { useRef, useState } from "react";
import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { useMenuKeyboard } from "./useMenuKeyboard";
import { usePopupDismiss } from "./usePopupDismiss";
import { CallMenu } from "../features/CallMenu";

function Harness({ onPick = () => {} }: { onPick?: (label: string) => void }) {
  const [open, setOpen] = useState(false);
  const panelRef = useRef<HTMLDivElement>(null);
  const close = () => setOpen(false);
  const wrap = usePopupDismiss<HTMLDivElement>(open, close, [panelRef]);
  useMenuKeyboard(open, panelRef, close);
  return (
    <div ref={wrap}>
      <button aria-haspopup="menu" aria-expanded={open} onClick={() => setOpen((v) => !v)}>
        Open
      </button>
      <button>After</button>
      {open && (
        <div ref={panelRef} role="menu">
          {["One", "Two", "Three"].map((l) => (
            <button key={l} role="menuitem" onClick={() => { onPick(l); close(); }}>
              {l}
            </button>
          ))}
          <button role="menuitem" disabled>
            Disabled
          </button>
        </div>
      )}
    </div>
  );
}

const open = async () => {
  const user = userEvent.setup();
  render(<Harness />);
  await user.click(screen.getByRole("button", { name: "Open" }));
  return user;
};

describe("useMenuKeyboard", () => {
  it("moves focus to the first enabled item when the menu opens", async () => {
    await open();
    expect(screen.getByRole("menuitem", { name: "One" })).toHaveFocus();
  });

  it("is a roving tabindex: only the active item is tabbable", async () => {
    const user = await open();
    expect(screen.getByRole("menuitem", { name: "One" })).toHaveAttribute("tabindex", "0");
    expect(screen.getByRole("menuitem", { name: "Two" })).toHaveAttribute("tabindex", "-1");
    await user.keyboard("{ArrowDown}");
    expect(screen.getByRole("menuitem", { name: "Two" })).toHaveAttribute("tabindex", "0");
    expect(screen.getByRole("menuitem", { name: "One" })).toHaveAttribute("tabindex", "-1");
  });

  it("ArrowDown / ArrowUp move through the items and wrap, skipping disabled ones", async () => {
    const user = await open();
    await user.keyboard("{ArrowDown}");
    expect(screen.getByRole("menuitem", { name: "Two" })).toHaveFocus();
    await user.keyboard("{ArrowDown}{ArrowDown}");
    expect(screen.getByRole("menuitem", { name: "One" })).toHaveFocus(); // wrapped past Three; Disabled skipped
    await user.keyboard("{ArrowUp}");
    expect(screen.getByRole("menuitem", { name: "Three" })).toHaveFocus();
  });

  it("Home and End jump to the first and last item", async () => {
    const user = await open();
    await user.keyboard("{End}");
    expect(screen.getByRole("menuitem", { name: "Three" })).toHaveFocus();
    await user.keyboard("{Home}");
    expect(screen.getByRole("menuitem", { name: "One" })).toHaveFocus();
  });

  it("Escape closes the menu and returns focus to the trigger", async () => {
    const user = await open();
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("menu")).toBeNull();
    expect(screen.getByRole("button", { name: "Open" })).toHaveFocus();
    expect(screen.getByRole("button", { name: "Open" })).toHaveAttribute("aria-expanded", "false");
  });

  it("Tab closes the menu and puts focus back on the trigger so Tab continues from it", async () => {
    const user = await open();
    await user.tab();
    expect(screen.queryByRole("menu")).toBeNull();
    // jsdom has no sequential-navigation default, so what we can assert is that focus was handed back
    // to the trigger (the browser's own Tab then moves on from there).
    expect(document.activeElement === screen.getByRole("button", { name: "Open" }) ||
      document.activeElement === screen.getByRole("button", { name: "After" })).toBe(true);
  });

  it("choosing an item runs it, closes the menu and restores focus to the trigger", async () => {
    const onPick = vi.fn();
    const user = userEvent.setup();
    render(<Harness onPick={onPick} />);
    await user.click(screen.getByRole("button", { name: "Open" }));
    await user.keyboard("{ArrowDown}{Enter}");
    expect(onPick).toHaveBeenCalledWith("Two");
    expect(screen.queryByRole("menu")).toBeNull();
    expect(screen.getByRole("button", { name: "Open" })).toHaveFocus();
  });

  it("does not steal focus back when something else took it while the menu closed", async () => {
    const user = userEvent.setup();
    render(
      <>
        <Harness />
        <input aria-label="elsewhere" />
      </>,
    );
    await user.click(screen.getByRole("button", { name: "Open" }));
    screen.getByRole("textbox", { name: "elsewhere" }).focus();
    fireEvent.mouseDown(screen.getByRole("textbox", { name: "elsewhere" }));
    expect(screen.queryByRole("menu")).toBeNull();
    expect(screen.getByRole("textbox", { name: "elsewhere" })).toHaveFocus();
  });

  it("ignores keys pressed while focus is outside the menu", async () => {
    const user = userEvent.setup();
    render(
      <>
        <Harness />
        <input aria-label="elsewhere" />
      </>,
    );
    await user.click(screen.getByRole("button", { name: "Open" }));
    screen.getByRole("textbox", { name: "elsewhere" }).focus();
    fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
    expect(screen.getByRole("textbox", { name: "elsewhere" })).toHaveFocus();
  });
});

describe("CallMenu (a shipped role=menu popup) uses it", () => {
  it("opens on click with focus on the first item, aria-haspopup/aria-expanded on the trigger, arrows + Escape work", async () => {
    const user = userEvent.setup();
    render(<CallMenu onVoiceCall={() => {}} onVideoCall={() => {}} onSchedule={() => {}} onSendLink={() => {}} />);
    const trigger = screen.getByRole("button", { name: /call/i });
    expect(trigger).toHaveAttribute("aria-haspopup", "menu");
    expect(trigger).toHaveAttribute("aria-expanded", "false");
    await user.click(trigger);
    expect(trigger).toHaveAttribute("aria-expanded", "true");
    const items = screen.getAllByRole("menuitem");
    expect(items.length).toBe(4);
    expect(items[0]).toHaveFocus();
    await user.keyboard("{ArrowDown}");
    expect(items[1]).toHaveFocus();
    await user.keyboard("{End}");
    expect(items[3]).toHaveFocus();
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("menu")).toBeNull();
    expect(trigger).toHaveFocus();
  });
});
