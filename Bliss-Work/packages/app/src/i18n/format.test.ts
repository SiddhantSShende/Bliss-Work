import { afterEach, describe, expect, it } from "vitest";
import i18n from "./index";
import { formatDurationCompact, formatMs, formatTotalDuration } from "./format";

afterEach(async () => {
  await i18n.changeLanguage("en");
});

describe("formatDurationCompact", () => {
  it("matches the long-standing English output", () => {
    expect(formatDurationCompact(0)).toBe("<1m");
    expect(formatDurationCompact(59_999)).toBe("<1m");
    expect(formatDurationCompact(60_000)).toBe("1m");
    expect(formatDurationCompact(3_600_000)).toBe("1h");
    expect(formatDurationCompact(5_400_000)).toBe("1h 30m");
  });
});

describe("formatMs (chart/stat durations)", () => {
  it("keeps the English m/h format", () => {
    expect(formatMs(0)).toBe("0");
    expect(formatMs(45 * 60_000)).toBe("45m");
    expect(formatMs(90 * 60_000)).toBe("1.5h");
    expect(formatMs(120 * 60_000)).toBe("2h");
    expect(formatMs(12 * 3_600_000)).toBe("12h");
  });

  it("follows the in-app language, not the browser's", async () => {
    await i18n.changeLanguage("ja");
    expect(formatMs(45 * 60_000)).toMatch(/45/);
    expect(formatMs(45 * 60_000)).not.toBe("45m".replace("m", "x"));
    await i18n.changeLanguage("zh");
    expect(formatMs(90 * 60_000)).toBe("1.5小时");
  });
});

describe("formatTotalDuration", () => {
  it("formats hours and minutes without decimals", () => {
    expect(formatTotalDuration(120 * 60_000)).toBe("2h");
    expect(formatTotalDuration(90 * 60_000)).toBe("1h 30m");
    expect(formatTotalDuration(45 * 60_000)).toBe("45m");
    expect(formatTotalDuration(60_000)).toBe("1m");
    expect(formatTotalDuration(0)).toBe("0m");
  });
  it("rounds to the nearest minute and does not cap hours", () => {
    expect(formatTotalDuration(29_000)).toBe("0m");
    expect(formatTotalDuration(31_000)).toBe("1m");
    expect(formatTotalDuration(59 * 60_000 + 40_000)).toBe("1h");
    expect(formatTotalDuration(1000 * 3_600_000 + 5 * 60_000)).toBe("1,000h 5m");
  });
  it("never renders NaN/Infinity/undefined for bad input", () => {
    for (const bad of [null, undefined, Number.NaN, Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY, -5_000]) {
      expect(formatTotalDuration(bad)).toBe("0m");
    }
  });
});
