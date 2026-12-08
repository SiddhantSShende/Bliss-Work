import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';

/**
 * Static guard: every screen of a remotely-controllable module is registered through gated(), with the RIGHT module, so a
 * kill switch also stops direct navigation (deep link, notification, stale back stack). A screen added to one of these
 * stacks without gating fails here.
 */
const nav = (f: string) => readFileSync(resolve(__dirname, '../../navigation', f), 'utf8');
const screens = (src: string) => [...src.matchAll(/<Stack\.Screen\s+name="(\w+)"\s+component=\{([^}]*)\}/g)].map((m) => ({ name: m[1], component: m[2] }));
const gatedFeature = (component: string) => /^gated\(\w+, '([\w.]+)'\)$/.exec(component.trim())?.[1] ?? null;

const EXPECT: Record<string, Record<string, string | null>> = {
  'TasksStackNavigator.tsx': { TasksList: 'module.tasks', TaskDetail: 'module.tasks', AssignTask: 'module.tasks', TasksCalendar: 'module.tasks' },
  'MeetingsStackNavigator.tsx': { MeetingsList: 'module.meetings', ScheduleMeeting: 'module.meetings', MeetingsAll: 'module.meetings', MeetingDetail: 'module.meetings' },
  'ChatsStackNavigator.tsx': {
    ChatsList: null, // hosts the Chats/Channels/Mail segments: gated per segment inside the screen (featureControl/segments)
    ChatConversation: 'module.chats',
    NewChat: 'module.chats',
    MailDetail: 'module.mail',
    MailCompose: 'module.mail',
    CreateChannel: 'module.channels',
    ChannelDetail: 'module.channels',
    ChannelConversation: 'module.channels',
    ChannelMembers: 'module.channels',
    ChannelFiles: 'module.channels',
    ChannelSettings: 'module.channels',
  },
  'MoreStackNavigator.tsx': {
    // never remotely hideable: account, security, organisation, sign-out live here
    MoreMenu: null, Account: null, Profile: null, StarHistory: null, Settings: null, MfaSettings: null, ActiveSessions: null, MyActivity: null, About: null, Org: null,
    Members: 'module.members', MemberDetail: 'module.members',
    Mail: 'module.mail', MailDetail: 'module.mail', MailCompose: 'module.mail',
    Channels: 'module.channels', CreateChannel: 'module.channels', ChannelDetail: 'module.channels', ChannelConversation: 'module.channels',
    ChannelMembers: 'module.channels', ChannelFiles: 'module.channels', ChannelSettings: 'module.channels',
  },
};

describe.each(Object.entries(EXPECT))('%s', (file, expected) => {
  const actual = Object.fromEntries(screens(nav(file)).map((s) => [s.name, gatedFeature(s.component)]));
  it('registers exactly the expected screens', () => {
    expect(Object.keys(actual).sort()).toEqual(Object.keys(expected).sort());
  });
  it('gates each module screen with the right module and leaves account/security screens ungated', () => {
    expect(actual).toEqual(expected);
  });
});

it('never gates authentication, settings, organisation or account screens', () => {
  for (const f of ['MoreStackNavigator.tsx']) {
    for (const s of screens(nav(f))) {
      if (['Account', 'Profile', 'Settings', 'MfaSettings', 'ActiveSessions', 'MyActivity', 'About', 'Org'].includes(s.name)) expect(gatedFeature(s.component)).toBeNull();
    }
  }
  expect(nav('AuthNavigator.tsx')).not.toContain('gated(');
});
