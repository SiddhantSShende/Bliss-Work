import { encodeMedia, type MediaItem } from '@taskboard/app/chatEnvelope';
import { applyStar, isUnsentMessageId, starFailureMessage, starHistoryLoadFailure, starredPreview } from '../starredMessages';

describe('applyStar', () => {
  it('stars: puts the message first and never duplicates it', () => {
    expect(applyStar(['b', 'c'], 'a', true)).toEqual(['a', 'b', 'c']);
    expect(applyStar(['a', 'b'], 'a', true)).toEqual(['a', 'b']);
    expect(applyStar(undefined, 'a', true)).toEqual(['a']);
  });
  it('unstars: removes only that message, and is a no-op when it was not starred', () => {
    expect(applyStar(['a', 'b'], 'a', false)).toEqual(['b']);
    expect(applyStar(['b'], 'a', false)).toEqual(['b']);
    expect(applyStar(undefined, 'a', false)).toEqual([]);
  });
});

describe('isUnsentMessageId', () => {
  it('recognises the optimistic temp id used before the server answers', () => {
    expect(isUnsentMessageId('temp:123')).toBe(true);
    expect(isUnsentMessageId('0b5c6f1e-0000-4000-8000-000000000001')).toBe(false);
  });
});

describe('starFailureMessage', () => {
  it('says so when the server has no star endpoint yet (404/405)', () => {
    expect(starFailureMessage({ status: 404 })).toMatch(/isn't available on this server/);
    expect(starFailureMessage({ status: 405 })).toMatch(/isn't available on this server/);
  });
  it('explains a refusal and falls back to a generic retry message', () => {
    expect(starFailureMessage({ status: 403 })).toMatch(/can't star/);
    expect(starFailureMessage(new TypeError('Network request failed'))).toMatch(/try again/);
    expect(starFailureMessage(null)).toMatch(/try again/);
  });
});

describe('starredPreview', () => {
  const item = (over: Partial<MediaItem>): MediaItem => ({ id: 'a1', name: 'file.bin', size: 10, mime: 'application/octet-stream', ...over });
  it('shows plain text as is', () => {
    expect(starredPreview('Can you join at 3?')).toBe('Can you join at 3?');
  });
  it('names a photo, a file and a multi-item message instead of showing the encoded envelope', () => {
    expect(starredPreview(encodeMedia([item({ name: 'sunset.jpg', mime: 'image/jpeg' })]))).toBe('Photo · sunset.jpg');
    expect(starredPreview(encodeMedia([item({ name: 'report.pdf', mime: 'application/pdf' })]))).toBe('File · report.pdf');
    expect(starredPreview(encodeMedia([item({ id: 'a', mime: 'image/png' }), item({ id: 'b', mime: 'image/png' })]))).toBe('Photo · 2 items');
    expect(starredPreview(encodeMedia([item({ name: 'clip.mp4', mime: 'video/mp4' })]))).toBe('Video · clip.mp4');
  });
  it('never leaks the raw envelope JSON', () => {
    expect(starredPreview(encodeMedia([item({ mime: 'image/png' })]))).not.toContain('{');
  });
});

describe('starHistoryLoadFailure', () => {
  it('names a server without the star endpoints, and is generic otherwise', () => {
    expect(starHistoryLoadFailure({ status: 404 })).toMatch(/aren't available on this server/);
    expect(starHistoryLoadFailure({ status: 405 })).toMatch(/aren't available on this server/);
    expect(starHistoryLoadFailure({ status: 500 })).toBe('Unable to load starred messages');
    expect(starHistoryLoadFailure(new Error('offline'))).toBe('Unable to load starred messages');
  });
});
