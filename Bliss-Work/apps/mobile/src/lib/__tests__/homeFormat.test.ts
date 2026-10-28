import { activityAgo, countText, greeting, overviewDate } from '../homeFormat';

describe('overviewDate', () => {
  it('reads like the date chip: "Oct 15, Wed"', () => {
    expect(overviewDate(new Date(2026, 9, 15))).toBe('Oct 15, Thu');
    expect(overviewDate(new Date(2026, 0, 1))).toBe('Jan 1, Thu');
    expect(overviewDate(new Date(2025, 11, 31))).toBe('Dec 31, Wed');
  });
});

describe('activityAgo', () => {
  const ago = (ms: number) => new Date(Date.now() - ms).toISOString();
  it('says "ago" for minutes, hours and days, and "now" for the last minute', () => {
    expect(activityAgo(ago(30_000))).toBe('now');
    expect(activityAgo(ago(5 * 60_000))).toBe('5m ago');
    expect(activityAgo(ago(2 * 3_600_000))).toBe('2h ago');
    expect(activityAgo(ago(3 * 86_400_000))).toBe('3d ago');
  });
  it('falls back to a plain date after a week', () => {
    expect(activityAgo(ago(20 * 86_400_000))).not.toMatch(/ago/);
  });
});

describe('countText', () => {
  it('pads to two digits, and caps at 99+', () => {
    expect(countText(0, true)).toBe('00');
    expect(countText(3, true)).toBe('03');
    expect(countText(42, true)).toBe('42');
    expect(countText(99, true)).toBe('99');
    expect(countText(100, true)).toBe('99+');
    expect(countText(5000, true)).toBe('99+');
  });
  it('shows a dash until the figure has loaded — never a made-up zero', () => {
    expect(countText(0, false)).toBe('–');
    expect(countText(7, false)).toBe('–');
  });
  it('never shows a negative number', () => {
    expect(countText(-4, true)).toBe('00');
  });
});

describe('greeting', () => {
  it('follows the hour', () => {
    expect(greeting(6)).toBe('Good morning');
    expect(greeting(11)).toBe('Good morning');
    expect(greeting(12)).toBe('Good afternoon');
    expect(greeting(16)).toBe('Good afternoon');
    expect(greeting(17)).toBe('Good evening');
    expect(greeting(23)).toBe('Good evening');
  });
});
