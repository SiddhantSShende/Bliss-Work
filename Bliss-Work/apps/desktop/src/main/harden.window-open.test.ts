/**
 * The desktop security model does not allow ANY page to open a window inside the app: window.open and
 * target="_blank" are denied and, only when the URL is plain https, handed to the system browser. This holds for
 * every origin, payment pages included; a payment flow never depends on a popup talking back to the app, because
 * the server (not the page) decides when a payment is complete.
 */
import { beforeEach, describe, expect, it, vi } from "vitest";

const electron = vi.hoisted(() => ({ openExternal: vi.fn() }));
vi.mock("electron", () => ({ shell: { openExternal: electron.openExternal } }));
vi.mock("./screenshot-guard", () => ({ watchCaptureKeys: vi.fn(), applyContentProtection: vi.fn() }));

import { hardenWebContents } from "./harden";

function harden() {
  let openHandler: (d: { url: string }) => { action: string } = () => ({ action: "allow" });
  const wc = {
    setWindowOpenHandler: vi.fn((h) => { openHandler = h; }),
    on: vi.fn(),
  };
  hardenWebContents(wc as never, "main");
  return { open: (url: string) => openHandler({ url }) };
}

describe("window.open from any page", () => {
  beforeEach(() => {
    electron.openExternal.mockClear();
    vi.spyOn(console, "warn").mockImplementation(() => {});
  });

  it.each([
    "https://example.com/popup",
    "https://secure.somebank.example/3ds/acs?x=1",
  ])("never creates an in-app window for %s: it is denied and sent to the system browser", (url) => {
    const { open } = harden();
    expect(open(url)).toEqual({ action: "deny" });
    expect(electron.openExternal).toHaveBeenCalledWith(new URL(url).toString());
  });

  it.each(["about:blank", "", "javascript:alert(1)", "http://example.com/x", "file:///etc/passwd", "https://u:p@example.com/"])(
    "refuses to open %j anywhere, and still denies the window",
    (url) => {
      const { open } = harden();
      expect(open(url)).toEqual({ action: "deny" });
      expect(electron.openExternal).not.toHaveBeenCalled();
    },
  );
});
