import { parseChatEnvelope, readablePrefix } from '@taskboard/app/chatEnvelope';

/** Pure helpers for starred messages (a personal bookmark kept by the server). See hooks/useStarredMessages. */

/** The ids list after starring/unstarring one message (newest star first, never duplicated). */
export function applyStar(ids: readonly string[] | undefined, messageId: string, on: boolean): string[] {
  const rest = (ids ?? []).filter((id) => id !== messageId);
  return on ? [messageId, ...rest] : rest;
}

/** A message that has not reached the server yet (optimistic send) cannot be starred. */
export const isUnsentMessageId = (id: string) => id.startsWith('temp:');

/** Wording for a failed star request; an older server without the endpoint answers 404/405. */
export function starFailureMessage(error: unknown): string {
  const status = (error as { status?: unknown } | null)?.status;
  if (status === 404 || status === 405) return "Starring isn't available on this server yet.";
  if (status === 403) return "You can't star this message.";
  return "Couldn't update the star. Please try again.";
}

/** One-line text for a starred message: its words, or what it carries (a photo, a file). */
export function starredPreview(body: string): string {
  const env = parseChatEnvelope(body);
  if (!env) return readablePrefix(body).trim() || 'Message';
  if (env.kind === 'media') {
    const first = env.items[0];
    if (!first) return 'Attachment';
    const label = first.mime.startsWith('image/') ? 'Photo' : first.mime.startsWith('video/') ? 'Video' : 'File';
    return env.items.length > 1 ? `${label} · ${env.items.length} items` : `${label} · ${first.name}`;
  }
  if (env.kind === 'location') return 'Location';
  return readablePrefix(body).trim() || 'Message';
}

/** Why the Starred messages list could not load. A server without the star endpoints answers 404/405. */
export function starHistoryLoadFailure(error: unknown): string {
  const status = (error as { status?: unknown } | null)?.status;
  if (status === 404 || status === 405) return "Starred messages aren't available on this server yet";
  return 'Unable to load starred messages';
}
