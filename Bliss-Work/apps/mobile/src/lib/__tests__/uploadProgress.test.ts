import { createProgressTracker, MAX_IN_FLIGHT_RATIO, percentOf } from '../uploadProgress';

describe('createProgressTracker', () => {
  it('reports loaded / total while the numbers are sane', () => {
    const t = createProgressTracker();
    expect(t.update(250, 1000)).toBeCloseTo(0.25);
    expect(t.update(500, 1000)).toBeCloseTo(0.5);
  });

  it('THE BUG: React Native under-reports total (InputStream.available) so loaded runs past it — never above 100%', () => {
    // A 10 MB photo whose stream only "had" 4 MB available: total 4 MB, bytes written climb to 10 MB.
    const t = createProgressTracker(10_000_000);
    const seen = [1_000_000, 4_000_000, 6_000_000, 8_000_000, 10_000_000].map((loaded) => t.update(loaded, 4_000_000));
    for (const r of seen) {
      expect(r).toBeLessThanOrEqual(MAX_IN_FLIGHT_RATIO);
      expect(percentOf(r)).toBeLessThanOrEqual(99);
    }
    // And, thanks to the real file size, it climbs honestly instead of sitting at the cap from the first tick.
    expect(seen[1]).toBeCloseTo(0.4);
    expect(seen[3]).toBeCloseTo(0.8);
  });

  it('with no known file size, loaded beyond total holds just short of full instead of claiming 200%', () => {
    const t = createProgressTracker();
    expect(t.update(8_000_000, 4_000_000)).toBe(MAX_IN_FLIGHT_RATIO);
    expect(t.update(16_000_000, 4_000_000)).toBe(MAX_IN_FLIGHT_RATIO);
  });

  it('never reaches 1 on its own — only the server confirming may show 100%', () => {
    const t = createProgressTracker(1000);
    expect(t.update(1000, 1000)).toBe(MAX_IN_FLIGHT_RATIO);
    expect(t.update(1000, 1000)).toBeLessThan(1);
  });

  it('only moves forward within one attempt', () => {
    const t = createProgressTracker();
    t.update(600, 1000);
    expect(t.update(600, 1000)).toBeCloseTo(0.6);
    expect(t.update(620, 1000)).toBeCloseTo(0.62);
  });

  it('starts again from 0 when the body is written again (an internal retry: loaded goes backwards)', () => {
    const t = createProgressTracker();
    t.update(900, 1000);
    expect(t.update(100, 1000)).toBeCloseTo(0.1); // not stuck at 0.9, not a negative step
    expect(t.update(300, 1000)).toBeCloseTo(0.3);
  });

  it('restart() (a new attempt after a token refresh) begins again from 0', () => {
    const t = createProgressTracker(1000);
    t.update(800, 1000);
    t.restart();
    expect(t.ratio).toBe(0);
    expect(t.update(100, 1000)).toBeCloseTo(0.1);
  });

  it('ignores garbage numbers and stays where it was', () => {
    const t = createProgressTracker();
    t.update(500, 1000);
    expect(t.update(Number.NaN, 1000)).toBeCloseTo(0.5);
    expect(t.update(-5, 1000)).toBeCloseTo(0.5);
    expect(t.update(600, Number.NaN)).toBeCloseTo(0.5); // no total and no known size: nothing to measure against, unchanged
  });

  it('uses the known file size when the transport gives no total at all', () => {
    const t = createProgressTracker(2000);
    expect(t.update(500, 0)).toBeCloseTo(0.25);
  });
});

describe('percentOf', () => {
  it('is always a whole number within 0..100', () => {
    expect(percentOf(0)).toBe(0);
    expect(percentOf(0.426)).toBe(43);
    expect(percentOf(1)).toBe(100);
    expect(percentOf(2)).toBe(100); // the old display of 200%
    expect(percentOf(-1)).toBe(0);
    expect(percentOf(Number.NaN)).toBe(0);
    expect(percentOf(Number.POSITIVE_INFINITY)).toBe(0);
  });
});
