/**
 * A-09 / A-04: the Lightbox is a real modal dialog — Escape closes it, Tab stays inside, focus is moved in on open and
 * given back on close — and zooming an image is a keyboard-operable toggle button, not only a click on the picture.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { Lightbox } from "./Lightbox";
import type { MediaItem } from "../lib/chatEnvelope";

const img: MediaItem = { id: "i1", name: "photo.png", size: 10, mime: "image/png" };

beforeEach(() => {
  vi.stubGlobal("fetch", vi.fn(async () => ({ ok: true, status: 200, blob: async () => new Blob(["x"]) })));
});
afterEach(() => vi.unstubAllGlobals());

function mount(onClose = vi.fn()) {
  const utils = render(
    <>
      <button>opener</button>
      <Lightbox items={[img]} index={0} urlFor={() => "https://files.test/i1"} onClose={onClose} onIndexChange={() => {}} />
    </>,
  );
  return { onClose, ...utils };
}

describe("Lightbox as a dialog", () => {
  it("is a labelled modal dialog", () => {
    mount();
    const dialog = screen.getByRole("dialog", { name: "photo.png" });
    expect(dialog).toHaveAttribute("aria-modal", "true");
  });

  it("Escape closes it", async () => {
    const { onClose } = mount();
    await userEvent.keyboard("{Escape}");
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("moves focus inside on open (not onto the Close button, so a stray Enter does not dismiss it)", () => {
    mount();
    const dialog = screen.getByRole("dialog");
    expect(dialog.contains(document.activeElement)).toBe(true);
  });

  it("Tab does not leave the dialog", async () => {
    mount();
    const dialog = screen.getByRole("dialog");
    for (let i = 0; i < 6; i++) {
      await userEvent.tab();
      expect(dialog.contains(document.activeElement), `after Tab #${i + 1}`).toBe(true);
    }
    for (let i = 0; i < 6; i++) {
      await userEvent.tab({ shift: true });
      expect(dialog.contains(document.activeElement), `after Shift+Tab #${i + 1}`).toBe(true);
    }
  });

  it("gives focus back to what opened it", async () => {
    const opener = document.createElement("button");
    document.body.appendChild(opener);
    opener.focus();
    const { unmount } = mount();
    unmount();
    expect(document.activeElement).toBe(opener);
    opener.remove();
  });
});

describe("zoom is a toggle button", () => {
  it("has a name, starts unpressed, and flips aria-pressed from the keyboard", async () => {
    mount();
    const zoom = await screen.findByRole("button", { name: "Zoom image" });
    expect(zoom).toHaveAttribute("aria-pressed", "false");
    zoom.focus();
    await userEvent.keyboard("{Enter}");
    expect(zoom).toHaveAttribute("aria-pressed", "true");
    await userEvent.keyboard(" ");
    expect(zoom).toHaveAttribute("aria-pressed", "false");
  });
});
