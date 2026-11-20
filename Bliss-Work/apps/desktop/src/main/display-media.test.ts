import { describe, expect, it } from "vitest";
import type { DesktopCapturerSource } from "electron";
import { displayMediaStreams } from "./display-media";

const screen = { id: "screen:0:0", name: "Screen 1" } as DesktopCapturerSource;

describe("displayMediaStreams", () => {
  it("never attaches audio to a share that did not ask for it", () => {
    for (const platform of ["win32", "darwin", "linux"] as const) {
      expect(displayMediaStreams(screen, false, platform)).toEqual({ video: screen });
    }
  });

  it("attaches system loopback audio on Windows when asked", () => {
    expect(displayMediaStreams(screen, true, "win32")).toEqual({ video: screen, audio: "loopback" });
  });

  it("does not pretend to offer system audio on macOS or Linux", () => {
    expect(displayMediaStreams(screen, true, "darwin")).toEqual({ video: screen });
    expect(displayMediaStreams(screen, true, "linux")).toEqual({ video: screen });
  });

  it("treats no source as a cancelled share", () => {
    expect(displayMediaStreams(undefined, true, "win32")).toEqual({});
  });
});
