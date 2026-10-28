import { timeAgo } from './timeAgo';

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
const DAYS = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'];

/** The date chip on Today's Overview: "Oct 15, Wed". */
export function overviewDate(d: Date): string {
  return `${MONTHS[d.getMonth()]} ${d.getDate()}, ${DAYS[d.getDay()]}`;
}

/** "2h ago", "5m ago", "now"; older than a week falls back to the date ("Oct 3"). */
export function activityAgo(iso: string): string {
  const short = timeAgo(iso);
  return /^\d+[mhd]$/.test(short) ? `${short} ago` : short;
}

/**
 * A count as the overview shows it: zero-padded to two digits ("03"), "99+" past that — and "–" while the figure
 * has not loaded (a failed or pending request must not read as a real zero).
 */
export function countText(value: number, loaded: boolean): string {
  if (!loaded) return '–';
  if (value > 99) return '99+';
  return String(Math.max(0, value)).padStart(2, '0');
}

/** "Good morning" / "Good afternoon" / "Good evening" for the local hour. */
export function greeting(hour: number): string {
  if (hour < 12) return 'Good morning';
  if (hour < 17) return 'Good afternoon';
  return 'Good evening';
}
