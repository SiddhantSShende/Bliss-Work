import * as fs from 'node:fs';
import * as path from 'node:path';

/**
 * A screen that runs BEHIND the floating bar (see barInset.ts and stacks.test.tsx) must pad the end of its scrolling
 * content with the bar's height, or its last row could never be scrolled clear of the bar. Each file below holds the
 * scroll container(s) of such a screen, and how many of them there are.
 */
const SCREENS = path.join(__dirname, '../../screens');
const SCROLLERS: Record<string, number> = {
  'home/HomeDashboardScreen.tsx': 1,
  'chats/ChatsTabView.tsx': 1,
  'chats/ChannelsTabView.tsx': 1,
  'chats/BrowseChannelsView.tsx': 1,
  'mail/MailBox.tsx': 1, // one shared list style for both lists (Drafts and the folders)
  'tasks/TasksListScreen.tsx': 2,
  'tasks/TasksCalendarScreen.tsx': 1,
  'meetings/MeetingsListScreen.tsx': 2,
  'meetings/MeetingsAllScreen.tsx': 1,
  'more/MoreMenuScreen.tsx': 1,
  'more/SettingsScreen.tsx': 1,
  'more/OrgScreen.tsx': 1,
  'more/MembersScreen.tsx': 2,
  'more/MyActivityScreen.tsx': 1,
  'more/StarHistoryScreen.tsx': 1,
  'more/ActiveSessionsScreen.tsx': 1,
};
const read = (f: string) => fs.readFileSync(path.join(SCREENS, f), 'utf8');
const count = (text: string, needle: RegExp) => (text.match(needle) ?? []).length;

describe.each(Object.entries(SCROLLERS))('%s', (file, n) => {
  it(`pads its ${n} scroll container(s) with the bar height`, () => {
    const text = read(file);
    expect(text).toContain("from '../../navigation/barInset'");
    expect(text).toContain('useBarInset()');
    expect(count(text, /contentContainerStyle[=:]\s*\{?\s*padForBar\(/g)).toBe(n);
  });
});

it('the meeting page, which sizes its own padding, uses the bar height too', () => {
  const text = read('meetings/MeetingDetailScreen.tsx');
  expect(text).toContain('useBarInset()');
  expect(text).toMatch(/paddingBottom: \(barInset > 0 \? barInset : insets\.bottom\) \+ 32/);
});

it('the compose button of the mail list lifts above the bar', () => {
  expect(read('mail/MailBox.tsx')).toMatch(/styles\.fab, \{ bottom: spacing\.lg \+ barInset \}/);
});

it('a screen with buttons pinned below its scroll area stays above the bar (the task page)', () => {
  const text = read('tasks/TaskDetailScreen.tsx');
  expect(text).not.toContain('useBarInset');
  expect(text).toContain('Outside the scroll area');
});
