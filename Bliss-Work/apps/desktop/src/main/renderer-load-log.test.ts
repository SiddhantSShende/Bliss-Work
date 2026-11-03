import { describe, expect, it, vi } from "vitest";

vi.mock("electron", () => ({ app: { getPath: () => "/tmp" } }));

import { formatLoadFailure } from "./renderer-load-log";

describe("formatLoadFailure", () => {
  it("records the Chromium error and the URL", () => {
    const line = formatLoadFailure(
      -6,
      "ERR_FILE_NOT_FOUND",
      "file:///C:/app/resources/app.asar/out/renderer/index.html",
      new Date("2026-11-03T00:00:00Z"),
    );
    expect(line).toBe(
      "2026-11-03T00:00:00.000Z did-fail-load ERR_FILE_NOT_FOUND (-6) file:///C:/app/resources/app.asar/out/renderer/index.html\n",
    );
  });

  it("drops query strings and fragments so tokens can never be logged", () => {
    const line = formatLoadFailure(-2, "ERR_FAILED", "file:///x/index.html?token=secret#frag");
    expect(line).not.toContain("secret");
    expect(line).not.toContain("frag");
  });
});
