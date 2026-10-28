import type { ChannelDTO, UserDTO } from '@taskboard/shared';

/**
 * The logic behind the Forward sheet, free of React so it can be tested: who can be picked (members, then
 * channels), search across both, and Select All.
 *
 * Both lists are the COMPLETE authorized sets, not pages: `api.directory()` is the whole workspace directory
 * and `api.channels()` is every channel the signed-in user belongs to (the server only returns channels they
 * are in — `openChannels`, the browse-and-join directory, is deliberately not used). So "Select all" selects
 * everything that matches the current search, and the sheet says how many that is. The server re-checks every
 * destination on forward and reports a refusal per destination.
 */

export type RecipientKind = 'user' | 'channel';

export interface ForwardRecipient {
  kind: RecipientKind;
  id: string;
  /** What the row shows. */
  name: string;
  /** Second line: a member's role, or a channel's member count. */
  subtitle: string;
  avatarUrl?: string | null;
}

/** Members and channels can share an id space in theory; the key never collides. */
export const recipientKey = (r: Pick<ForwardRecipient, 'kind' | 'id'>): string => `${r.kind}:${r.id}`;

export function memberRecipients(users: readonly UserDTO[]): ForwardRecipient[] {
  return users.map((u) => ({
    kind: 'user' as const,
    id: u.id,
    name: u.displayName,
    subtitle: u.roles.includes('org_admin') ? 'Admin' : 'Member',
    avatarUrl: u.avatarUrl,
  }));
}

/** Channels the caller belongs to, A→Z (the server's order is by recent activity, which is no help in a picker). */
export function channelRecipients(channels: readonly ChannelDTO[]): ForwardRecipient[] {
  return [...channels]
    .sort((a, b) => a.name.localeCompare(b.name))
    .map((c) => ({
      kind: 'channel' as const,
      id: c.id,
      name: c.name,
      subtitle: `${c.memberCount} ${c.memberCount === 1 ? 'member' : 'members'}${c.isLocked ? ' · Private' : ''}`,
    }));
}

/** Every word of the query must appear in the name or subtitle. An empty query matches everyone. */
export function matchesRecipient(r: ForwardRecipient, query: string): boolean {
  const words = query.toLocaleLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) return true;
  const hay = `${r.name}\n${r.subtitle}`.toLocaleLowerCase();
  return words.every((w) => hay.includes(w));
}

export const filterRecipients = (all: readonly ForwardRecipient[], query: string): ForwardRecipient[] => all.filter((r) => matchesRecipient(r, query));

/** Everything in `visible` becomes selected, on top of what was already selected elsewhere. */
export function selectAll(selected: ReadonlySet<string>, visible: readonly ForwardRecipient[]): Set<string> {
  const next = new Set(selected);
  for (const r of visible) next.add(recipientKey(r));
  return next;
}

/** Everything in `visible` becomes unselected; picks hidden by the search stay. */
export function deselectAll(selected: ReadonlySet<string>, visible: readonly ForwardRecipient[]): Set<string> {
  const next = new Set(selected);
  for (const r of visible) next.delete(recipientKey(r));
  return next;
}

/** Whether every one of `visible` is selected (false for an empty list: there is nothing to select). */
export const allSelected = (selected: ReadonlySet<string>, visible: readonly ForwardRecipient[]): boolean =>
  visible.length > 0 && visible.every((r) => selected.has(recipientKey(r)));

export function toggle(selected: ReadonlySet<string>, r: ForwardRecipient): Set<string> {
  const next = new Set(selected);
  const k = recipientKey(r);
  if (next.has(k)) next.delete(k);
  else next.add(k);
  return next;
}

/** The selected recipients, members first then channels, in list order — only ones that still exist. */
export function selectedRecipients(selected: ReadonlySet<string>, members: readonly ForwardRecipient[], channels: readonly ForwardRecipient[]): ForwardRecipient[] {
  return [...members, ...channels].filter((r) => selected.has(recipientKey(r)));
}

export function countByKind(list: readonly ForwardRecipient[]): { members: number; channels: number; total: number } {
  const channels = list.filter((r) => r.kind === 'channel').length;
  return { members: list.length - channels, channels, total: list.length };
}

/** "3 selected · 2 members, 1 channel" */
export function selectionSummary(list: readonly ForwardRecipient[]): string {
  const { members, channels, total } = countByKind(list);
  if (total === 0) return 'None selected';
  const parts: string[] = [];
  if (members > 0) parts.push(`${members} ${members === 1 ? 'member' : 'members'}`);
  if (channels > 0) parts.push(`${channels} ${channels === 1 ? 'channel' : 'channels'}`);
  return `${total} selected · ${parts.join(', ')}`;
}

export interface ForwardOutcome {
  delivered: number;
  failed: { recipient: ForwardRecipient; reason: string }[];
}

/** Match the server's per-destination results back to who was picked, in words a person can act on. */
export function summarizeForward(
  recipients: readonly ForwardRecipient[],
  results: readonly { targetKind: RecipientKind; targetId: string; ok: boolean; error?: string }[],
): ForwardOutcome {
  const byKey = new Map(results.map((r) => [`${r.targetKind}:${r.targetId}`, r]));
  const failed: ForwardOutcome['failed'] = [];
  let delivered = 0;
  for (const r of recipients) {
    const res = byKey.get(recipientKey(r));
    if (res?.ok) delivered += 1;
    else failed.push({ recipient: r, reason: res?.error === 'forbidden' ? "you can't send there" : "it couldn't be delivered" });
  }
  return { delivered, failed };
}

/** The alert for a finished forward: a title and a body. `messageCount` > 1 is a multi-message forward. */
export function forwardMessageFor(outcome: ForwardOutcome, total: number, messageCount = 1): { title: string; body?: string } {
  const what = messageCount === 1 ? 'message' : `${messageCount} messages`;
  const noun = messageCount === 1 ? 'Message' : `${messageCount} messages`;
  if (outcome.failed.length === 0) {
    if (messageCount === 1) return { title: total === 1 ? 'Message forwarded' : `Message forwarded to ${total} recipients` };
    return { title: total === 1 ? `${noun} forwarded` : `${noun} forwarded to ${total} recipients` };
  }
  if (outcome.delivered === 0) {
    return { title: `Couldn't forward ${what}`, body: outcome.failed.length === 1 ? `${outcome.failed[0]!.recipient.name}: ${outcome.failed[0]!.reason}.` : "It wasn't delivered to anyone. Please try again." };
  }
  const lines = outcome.failed.slice(0, 5).map((f) => `• ${f.recipient.name} — ${f.reason}`);
  const more = outcome.failed.length > 5 ? `\n…and ${outcome.failed.length - 5} more` : '';
  return { title: 'Forwarded with errors', body: `Delivered to ${outcome.delivered} of ${total}.\n${lines.join('\n')}${more}` };
}
