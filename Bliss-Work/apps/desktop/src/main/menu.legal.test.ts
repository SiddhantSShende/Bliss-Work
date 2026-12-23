/**
 * MSA-14: the desktop Help menu carries the Privacy Policy and Terms of Service,
 * usable before sign-in (the menu exists from app start), and they leave through
 * the same https-only allow-list as every other external open.
 */
import { beforeEach, describe, expect, it, vi } from "vitest";
import { LEGAL_URLS } from "@taskboard/shared";

const e = vi.hoisted(() => ({
  openExternal: vi.fn(),
  template: null as null | Array<{ role?: string; label?: string; submenu?: Array<{ label?: string; click?: () => void }> }>,
}));
vi.mock("electron", () => ({
  app: { name: "BlissWork", getVersion: () => "0.0.0" },
  Menu: { buildFromTemplate: (t: never) => { e.template = t; return {}; } },
  shell: { openExternal: e.openExternal },
  dialog: { showMessageBox: vi.fn() },
}));
vi.mock("./assets", () => ({ appIcon: () => undefined }));
vi.mock("./screenshot-guard", () => ({ watchCaptureKeys: vi.fn(), applyContentProtection: vi.fn() }));

import { buildAppMenu } from "./menu";
import { safeExternalUrl } from "../shared/external-url";

function helpItems() {
  buildAppMenu({ onShow: vi.fn(), onQuit: vi.fn(), onPreferences: vi.fn() });
  const help = e.template!.find((m) => m.role === "help");
  return help!.submenu!;
}

beforeEach(() => e.openExternal.mockClear());

describe("Help menu legal entries", () => {
  it("has Privacy Policy and Terms of Service", () => {
    const labels = helpItems().map((i) => i.label);
    expect(labels).toContain("Privacy Policy");
    expect(labels).toContain("Terms of Service");
  });

  it.each([
    ["Privacy Policy", LEGAL_URLS.privacyPolicy],
    ["Terms of Service", LEGAL_URLS.termsOfService],
  ])("%s opens %s in the system browser", (label, url) => {
    helpItems().find((i) => i.label === label)!.click!();
    expect(e.openExternal).toHaveBeenCalledTimes(1);
    expect(e.openExternal).toHaveBeenCalledWith(new URL(url).toString());
  });
});

describe("the external-URL allow-list accepts every public legal URL", () => {
  it.each(Object.entries(LEGAL_URLS))("%s", (_name, url) => {
    expect(safeExternalUrl(url)).toBe(new URL(url).toString());
  });
});
