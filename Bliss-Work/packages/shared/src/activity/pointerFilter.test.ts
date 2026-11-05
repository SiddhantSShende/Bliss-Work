import { describe, expect, it } from "vitest";
import { PointerFilter } from "./pointerFilter";

describe("PointerFilter", () => {
  it("ignores sensor jitter however often it fires", () => {
    const f = new PointerFilter(32, 1000);
    let hits = 0;
    // ±1 px at 1000 Hz for ten seconds: a long path, no excursion.
    for (let t = 0; t < 10_000; t++) if (f.step(t % 2 ? 1 : -1, 0, t)) hits++;
    expect(hits).toBe(0);
  });

  it("ignores a hand resting on the mouse (tiny drift)", () => {
    const f = new PointerFilter(32, 1000);
    let hits = 0;
    for (let t = 0; t < 5_000; t += 8) if (f.step(0.2, 0.1, t)) hits++;
    expect(hits).toBe(0);
  });

  it("recognises a deliberate movement", () => {
    const f = new PointerFilter(32, 1000);
    let hit = false;
    for (let t = 0; t < 200; t += 8) hit = f.step(4, 0, t) || hit; // 25 events × 4px
    expect(hit).toBe(true);
  });

  it("re-arms after a hit, so one sweep is one hit", () => {
    const f = new PointerFilter(32, 1000);
    let hits = 0;
    for (let t = 0; t < 100; t += 8) if (f.step(4, 0, t)) hits++;
    expect(hits).toBeGreaterThanOrEqual(1);
    expect(hits).toBeLessThanOrEqual(2);
  });

  it("slow drift that never fits in a window is not meaningful", () => {
    const f = new PointerFilter(32, 1000);
    let hits = 0;
    for (let t = 0; t < 20_000; t += 100) if (f.step(1, 0, t)) hits++; // 10 px/s
    expect(hits).toBe(0);
  });

  it("rejects non-finite deltas and a clock that goes backwards", () => {
    const f = new PointerFilter(32, 1000);
    expect(f.step(NaN, 5, 1)).toBe(false);
    expect(f.step(Infinity, 0, 2)).toBe(false);
    expect(f.step(40, 0, 1000)).toBe(true);
    expect(f.step(40, 0, 10)).toBe(true); // window re-armed, still works
  });
});
