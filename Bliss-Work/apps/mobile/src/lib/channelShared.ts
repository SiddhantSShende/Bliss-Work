import { parseChatEnvelope, readablePrefix, type MediaItem } from '@taskboard/app/chatEnvelope';

/**
 * What a channel's messages have shared — the Media / Links / Docs sections of Channel Info.
 *
 * Derived from message history, not from a "list files" endpoint: there is none, and
 * message bodies are encrypted at rest so the server cannot tell which messages carry
 * attachments or links (see chatEnvelope.ts and ChannelFilesScreen). It therefore covers
 * what the app has loaded, and Channel Info offers "load older messages" to go further.
 * Attachment access itself stays server-checked: opening one resolves a short-lived signed
 * URL (`api.attachmentLinks`), re-authorised on every download.
 */
export interface SharedMessage {
  id: string;
  body: string;
  createdAt: string;
  kind?: string;
  deletedForAll?: boolean;
  senderDisplayName?: string;
  senderUsername?: string;
}

export interface SharedFile {
  item: MediaItem;
  messageId: string;
  sentAt: string;
  sender: string;
}

export interface SharedLink {
  url: string;
  host: string;
  messageId: string;
  sentAt: string;
  sender: string;
}

export interface ChannelShared {
  media: SharedFile[];
  docs: SharedFile[];
  links: SharedLink[];
}

const URL_PATTERN = /https?:\/\/[^\s<>"']+/gi;
const TRAILING_PUNCTUATION = /[.,;:!?)\]}]+$/;

/** Images and videos go to the Media tab; everything else is a document. */
export const isVisualMedia = (mime: string) => mime.startsWith('image/') || mime.startsWith('video/');

/** http(s) only — a `javascript:`/`file:`/`intent:` string pasted into chat must never become a tappable link. */
export function safeHttpUrl(raw: string): { url: string; host: string } | null {
  const cleaned = raw.replace(TRAILING_PUNCTUATION, '');
  try {
    const parsed = new URL(cleaned);
    if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return null;
    return { url: cleaned, host: parsed.host };
  } catch {
    return null;
  }
}

const byNewest = (a: { sentAt: string }, b: { sentAt: string }) => b.sentAt.localeCompare(a.sentAt);

export function collectChannelShared(messages: readonly SharedMessage[]): ChannelShared {
  const media: SharedFile[] = [];
  const docs: SharedFile[] = [];
  const links: SharedLink[] = [];
  const seenFiles = new Set<string>();
  const seenLinks = new Set<string>();

  // A video's poster frame is another attachment referenced by `thumbId`; it is not a file of its own.
  const posterIds = new Set<string>();
  for (const m of messages) {
    const env = m.deletedForAll ? null : parseChatEnvelope(m.body);
    if (env?.kind === 'media') for (const it of env.items) if (it.thumbId) posterIds.add(it.thumbId);
  }

  // Newest first, so the copy kept when something is shared twice is the most recent one.
  const ordered = [...messages].sort((a, b) => b.createdAt.localeCompare(a.createdAt));
  for (const m of ordered) {
    if (m.deletedForAll) continue; // a tombstone shares nothing
    const sender = m.senderDisplayName || m.senderUsername || '';
    const env = parseChatEnvelope(m.body);
    if (env) {
      if (env.kind !== 'media') continue;
      for (const item of env.items) {
        if (posterIds.has(item.id) || seenFiles.has(item.id)) continue;
        seenFiles.add(item.id);
        (isVisualMedia(item.mime) ? media : docs).push({ item, messageId: m.id, sentAt: m.createdAt, sender });
      }
      continue;
    }
    // System lines (a missed call, a screenshot notice) are not something a member shared.
    if (m.kind && m.kind !== 'text') continue;
    for (const raw of readablePrefix(m.body).match(URL_PATTERN) ?? []) {
      const safe = safeHttpUrl(raw);
      if (!safe || seenLinks.has(safe.url)) continue;
      seenLinks.add(safe.url);
      links.push({ ...safe, messageId: m.id, sentAt: m.createdAt, sender });
    }
  }
  media.sort(byNewest);
  docs.sort(byNewest);
  links.sort(byNewest);
  return { media, docs, links };
}

/**
 * Rename notices that older servers wrote into a channel ("X renamed channel from A to B"). A rename
 * is metadata, so the app no longer shows them; the rows stay in the history untouched. Only this one
 * kind is hidden — every other system entry (created, member added, screenshot notice…) still shows.
 */
export const isHiddenChannelNotice = (m: { kind?: string | null }) => m.kind === 'channel_renamed';
