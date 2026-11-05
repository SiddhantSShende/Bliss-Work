import { describe, expect, it } from "vitest";
import { pickDownloadedFile, pickDownloadedFileFor } from "./update-artifact";

const f = (url: string) => ({ url, sha512: url });
const MAC = [
  f("BlissWork-mac-x64.dmg"),
  f("BlissWork-mac-x64.zip"),
  f("BlissWork-mac-arm64.dmg"),
  f("BlissWork-mac-arm64.zip"),
];

describe("pickDownloadedFile", () => {
  it("macOS arm64 gets the arm64 zip, not files[0] (the x64 dmg)", () => {
    expect(pickDownloadedFile(MAC, "darwin", "arm64")?.url).toBe("BlissWork-mac-arm64.zip");
  });

  it("macOS x64 gets the x64 zip", () => {
    expect(pickDownloadedFile(MAC, "darwin", "x64")?.url).toBe("BlissWork-mac-x64.zip");
  });

  it("Windows gets the exe, ignoring blockmaps", () => {
    const files = [f("BlissWork-windows-x64.exe.blockmap"), f("BlissWork-windows-x64.exe")];
    expect(pickDownloadedFile(files, "win32", "x64")?.url).toBe("BlissWork-windows-x64.exe");
  });

  it("Linux gets the AppImage, not the deb", () => {
    const files = [f("BlissWork-linux-x64.deb"), f("BlissWork-linux-x64.AppImage")];
    expect(pickDownloadedFile(files, "linux", "x64")?.url).toBe("BlissWork-linux-x64.AppImage");
  });

  it("accepts a single universal installer that names no architecture", () => {
    expect(pickDownloadedFile([f("BlissWork.exe")], "win32", "arm64")?.url).toBe("BlissWork.exe");
  });

  it("reads x86_64 / aarch64 spellings", () => {
    const files = [f("app-x86_64.AppImage"), f("app-aarch64.AppImage")];
    expect(pickDownloadedFile(files, "linux", "x64")?.url).toBe("app-x86_64.AppImage");
    expect(pickDownloadedFile(files, "linux", "arm64")?.url).toBe("app-aarch64.AppImage");
  });

  it.each([
    ["no entry for the platform", [f("BlissWork-windows-x64.exe")], "linux", "x64"],
    ["only another architecture", [f("BlissWork-windows-x64.exe")], "win32", "arm64"],
    ["two matching entries (ambiguous)", [f("a-x64.exe"), f("b-x64.exe")], "win32", "x64"],
    ["an unsupported platform", [f("BlissWork-freebsd-x64.pkg")], "freebsd", "x64"],
    ["an empty list", [], "win32", "x64"],
  ] as const)("returns null for %s, so the caller fails closed", (_n, files, platform, arch) => {
    expect(pickDownloadedFile(files, platform as NodeJS.Platform, arch)).toBeNull();
  });
});

describe("pickDownloadedFileFor", () => {
  const nativeArm = { platform: "darwin", arch: "arm64", underArm64Translation: false } as const;
  const nativeIntel = { platform: "darwin", arch: "x64", underArm64Translation: false } as const;
  const rosetta = { platform: "darwin", arch: "x64", underArm64Translation: true } as const;

  it("native arm64 Mac gets the arm64 zip", () => {
    expect(pickDownloadedFileFor(MAC, nativeArm)?.url).toBe("BlissWork-mac-arm64.zip");
  });

  it("native Intel Mac gets the x64 zip", () => {
    expect(pickDownloadedFileFor(MAC, nativeIntel)?.url).toBe("BlissWork-mac-x64.zip");
  });

  // electron-updater's MacUpdater installs the arm64 zip here, so that is the
  // hash the second-source check must compare — process.arch says "x64".
  it("an x64 app under Rosetta is checked against the arm64 zip electron-updater will install", () => {
    expect(pickDownloadedFileFor(MAC, rosetta)?.url).toBe("BlissWork-mac-arm64.zip");
  });

  it("Rosetta falls back to x64 only when the manifest has no arm64 zip at all", () => {
    const x64Only = [f("BlissWork-mac-x64.dmg"), f("BlissWork-mac-x64.zip")];
    expect(pickDownloadedFileFor(x64Only, rosetta)?.url).toBe("BlissWork-mac-x64.zip");
  });

  it("fails closed rather than falling back to x64 when the arm64 zip is ambiguous", () => {
    const ambiguous = [f("a-mac-arm64.zip"), f("b-mac-arm64.zip"), f("BlissWork-mac-x64.zip")];
    expect(pickDownloadedFileFor(ambiguous, rosetta)).toBeNull();
  });

  it("an arm64 dmg alone does not count as an arm64 update (the updater installs the zip)", () => {
    const dmgOnly = [f("BlissWork-mac-arm64.dmg"), f("BlissWork-mac-x64.zip")];
    expect(pickDownloadedFileFor(dmgOnly, rosetta)?.url).toBe("BlissWork-mac-x64.zip");
  });

  // On Windows the same flag means x64-on-ARM64, but electron-updater keeps
  // installing the x64 build there: the pick must not move.
  it("does not change Windows or Linux, even when the translation flag is set", () => {
    const win = [f("BlissWork-windows-x64.exe")];
    expect(pickDownloadedFileFor(win, { platform: "win32", arch: "x64", underArm64Translation: true })?.url).toBe(
      "BlissWork-windows-x64.exe",
    );
    const linux = [f("BlissWork-linux-x64.AppImage")];
    expect(pickDownloadedFileFor(linux, { platform: "linux", arch: "x64", underArm64Translation: true })?.url).toBe(
      "BlissWork-linux-x64.AppImage",
    );
  });

  it("agrees with pickDownloadedFile whenever the process is not under translation", () => {
    for (const arch of ["arm64", "x64"]) {
      expect(pickDownloadedFileFor(MAC, { platform: "darwin", arch, underArm64Translation: false })).toEqual(
        pickDownloadedFile(MAC, "darwin", arch),
      );
    }
  });
});
