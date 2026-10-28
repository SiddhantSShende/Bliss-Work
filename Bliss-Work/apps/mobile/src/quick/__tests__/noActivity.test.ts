import * as fs from 'node:fs';
import * as path from 'node:path';
import type { ChannelDTO, ConversationDTO, StickyTaskDTO } from '@taskboard/shared';
import { recentActivity } from '../../lib/recentActivity';

/**
 * Quick Access (the launcher-icon popup) is a private shortcut: what it does must not turn into Recent Activity.
 *
 * Two things make that true today, and both are pinned here:
 *  1. Nothing in src/quick reports anything: no telemetry client, no activity timeline, no Recent Activity feed.
 *     (The mobile app never mounts the telemetry client at all; its timeline is fed server-side by the services.)
 *  2. Home's Recent Activity lists what OTHER people did, so a message or task you send from Quick Access can never
 *     appear in your own feed.
 */
const QUICK_DIR = path.join(__dirname, '..');
const sources = fs
  .readdirSync(QUICK_DIR)
  .filter((f) => /\.tsx?$/.test(f))
  .map((f) => ({ file: f, text: fs.readFileSync(path.join(QUICK_DIR, f), 'utf8') }));

describe('Quick Access does not report activity', () => {
  it('reads at least the five flow files', () => {
    expect(sources.map((s) => s.file)).toEqual(expect.arrayContaining(['QuickRoot.tsx', 'QuickShell.tsx', 'QuickChatScreen.tsx', 'QuickChannelScreen.tsx', 'QuickTaskScreen.tsx']));
  });

  it.each(sources)('$file has no telemetry, activity-timeline or Recent Activity code', ({ text }) => {
    const code = text.replace(/\/\*[\s\S]*?\*\//g, '').replace(/^\s*\/\/.*$/gm, '');
    expect(code).not.toMatch(/telemetry/i);
    expect(code).not.toMatch(/TelemetryBridge/);
    expect(code).not.toMatch(/activityTimeline/);
    expect(code).not.toMatch(/recentActivity|RecentActivity/);
    expect(code).not.toMatch(/trackEvent|recordActivity|logActivity/);
  });

  it('the Android activity hosts only the quick root, never the normal app (MainActivity)', () => {
    const kt = fs.readFileSync(path.join(QUICK_DIR, '../../android/app/src/main/java/com/mayank2109/blissworkmobile/QuickActionActivity.kt'), 'utf8');
    expect(kt).toContain('getMainComponentName(): String = "quick"');
    expect(kt.replace(/\/\*[\s\S]*?\*\//g, '')).not.toMatch(/startActivity|MainActivity::class/);
  });
});

describe('what Quick Access sends never shows in your own Recent Activity', () => {
  const ME = 'me-1';
  const now = new Date().toISOString();
  it('a chat message you sent', () => {
    const c = { id: 'c1', peerId: 'u2', peerUsername: 'asha', peerDisplayName: 'Asha', lastMessage: 'hi', lastMessageAt: now, lastMessageSender: 'Me', lastMessageSenderId: ME, cleared: false, unread: 0, blockedByMe: false, blockedByPeer: false } as unknown as ConversationDTO;
    expect(recentActivity({ conversations: [c], meId: ME })).toEqual([]);
  });
  it('a channel message you sent', () => {
    const ch = { id: 'ch1', name: 'ops', memberCount: 3, lastMessage: 'hi', lastMessageAt: now, lastMessageSender: 'Me', lastMessageSenderId: ME, cleared: false, unread: 0 } as unknown as ChannelDTO;
    expect(recentActivity({ channels: [ch], meId: ME })).toEqual([]);
  });
  it('a task you created', () => {
    const t = { taskId: 't1', title: 'x', senderId: ME, senderUsername: 'me', myStatus: 'SENT', assignedAt: now } as unknown as StickyTaskDTO;
    expect(recentActivity({ tasks: [t], meId: ME })).toEqual([]);
  });
});
