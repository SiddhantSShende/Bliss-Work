import { encodeMedia, type MediaItem } from '@taskboard/app/chatEnvelope';
import { collectChannelShared, isHiddenChannelNotice, isVisualMedia, safeHttpUrl, type SharedMessage } from '../channelShared';

const item = (over: Partial<MediaItem>): MediaItem => ({ id: 'a1', name: 'f', size: 100, mime: 'application/pdf', ...over });
let n = 0;
const msg = (body: string, over: Partial<SharedMessage> = {}): SharedMessage => ({
  id: `m${++n}`,
  body,
  createdAt: `2026-10-${String(10 + n).padStart(2, '0')}T09:00:00.000Z`,
  senderDisplayName: 'Mayank Sharma',
  ...over,
});

describe('collectChannelShared', () => {
  it('sorts photos/videos into Media and everything else into Docs, newest first', () => {
    const older = msg(encodeMedia([item({ id: 'img1', name: 'a.jpg', mime: 'image/jpeg' })]));
    const doc = msg(encodeMedia([item({ id: 'doc1', name: 'plan.pdf', mime: 'application/pdf' })]));
    const newer = msg(encodeMedia([item({ id: 'vid1', name: 'b.mp4', mime: 'video/mp4' }), item({ id: 'img2', name: 'c.png', mime: 'image/png' })]));
    const r = collectChannelShared([older, doc, newer]);
    expect(r.media.map((f) => f.item.id).sort()).toEqual(['img1', 'img2', 'vid1']);
    expect(r.media[r.media.length - 1]!.item.id).toBe('img1'); // oldest last
    expect(r.docs.map((f) => f.item.id)).toEqual(['doc1']);
    expect(r.docs[0]).toMatchObject({ sender: 'Mayank Sharma', messageId: doc.id });
  });

  it('lists an attachment once even when several messages reference it', () => {
    const a = msg(encodeMedia([item({ id: 'same', mime: 'image/png' })]));
    const b = msg(encodeMedia([item({ id: 'same', mime: 'image/png' })]));
    const r = collectChannelShared([a, b]);
    expect(r.media).toHaveLength(1);
    expect(r.media[0]!.messageId).toBe(b.id); // the newest copy wins
  });

  it("does not list a video's poster frame as a file of its own", () => {
    const m = msg(encodeMedia([item({ id: 'vid', mime: 'video/mp4', thumbId: 'poster' }), item({ id: 'poster', mime: 'image/jpeg' })]));
    const r = collectChannelShared([m]);
    expect(r.media.map((f) => f.item.id)).toEqual(['vid']);
  });

  it('ignores messages deleted for everyone, and system lines', () => {
    const gone = msg(encodeMedia([item({ id: 'x', mime: 'image/png' })]), { deletedForAll: true });
    const goneLink = msg('https://example.com/secret', { deletedForAll: true });
    const system = msg('Missed voice call https://example.com/call', { kind: 'call_missed' });
    const r = collectChannelShared([gone, goneLink, system]);
    expect(r).toEqual({ media: [], docs: [], links: [] });
  });

  it('extracts links from text, strips trailing punctuation, and de-duplicates', () => {
    const a = msg('Docs are at https://example.com/docs, thanks!');
    const b = msg('again https://example.com/docs and http://other.org/x?y=1.');
    const r = collectChannelShared([a, b]);
    expect(r.links.map((l) => l.url).sort()).toEqual(['http://other.org/x?y=1', 'https://example.com/docs']);
    expect(r.links.find((l) => l.url === 'https://example.com/docs')).toMatchObject({ host: 'example.com', messageId: b.id });
  });

  it('never turns the contents of an attachment envelope into links', () => {
    const m = msg(encodeMedia([item({ name: 'https://evil.example/a.pdf', mime: 'application/pdf' })]));
    expect(collectChannelShared([m]).links).toEqual([]);
  });
});

describe('safeHttpUrl', () => {
  it('accepts http(s) only', () => {
    expect(safeHttpUrl('https://example.com/a')).toEqual({ url: 'https://example.com/a', host: 'example.com' });
    expect(safeHttpUrl('javascript:alert(1)')).toBeNull();
    expect(safeHttpUrl('file:///etc/passwd')).toBeNull();
    expect(safeHttpUrl('intent://x#Intent;end')).toBeNull();
    expect(safeHttpUrl('not a url')).toBeNull();
  });
});

describe('isVisualMedia', () => {
  it('is images and videos', () => {
    expect(isVisualMedia('image/webp')).toBe(true);
    expect(isVisualMedia('video/mp4')).toBe(true);
    expect(isVisualMedia('application/pdf')).toBe(false);
  });
});

describe('isHiddenChannelNotice', () => {
  it('hides only the old rename notice, never another message or system entry', () => {
    expect(isHiddenChannelNotice({ kind: 'channel_renamed' })).toBe(true);
    for (const kind of [undefined, null, 'text', 'channel_created', 'channel_member_added', 'screenshot_attempt', 'call_missed']) {
      expect(isHiddenChannelNotice({ kind })).toBe(false);
    }
  });
});
