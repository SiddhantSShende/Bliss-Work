import { MAX_JUMBO_EMOJI, emojiClusters, emojiOnlyStyle } from '../emojiMessage';

const count = (s: string) => emojiClusters(s)?.length ?? null;

describe('single emoji (all kinds of "one emoji")', () => {
  it.each([
    ['a plain emoji', '😀'],
    ['a heart with its variation selector', '❤️'],
    ['a thumbs-up with a skin tone', '👍🏽'],
    ['a flag (two regional indicators)', '🇮🇳'],
    ['a family joined with zero-width joiners', '👨‍👩‍👧‍👦'],
    ['a profession ZWJ sequence', '👩🏽‍💻'],
    ['a rainbow flag (flag + variation selector + joiner)', '🏳️‍🌈'],
    ['a heart on fire', '❤️‍🔥'],
    ['a couple with a heart and two skin tones', '👩🏻‍❤️‍👨🏿'],
    ['a keycap', '1️⃣'],
    ['the England flag (a tag sequence)', '🏴󠁧󠁢󠁥󠁮󠁧󠁿'],
    ['a gender-sign sequence', '🏃‍♀️'],
    ['a text-style symbol with a skin tone', '☝🏽'],
    ['a default-emoji symbol from the BMP', '⭐'],
    ['a recent emoji block', '🫶'],
  ])('%s is exactly one emoji', (_name, text) => {
    expect(count(text)).toBe(1);
    expect(emojiOnlyStyle(text)?.count).toBe(1);
  });
});

describe('several emoji and no text', () => {
  it('counts each cluster, not each code point', () => {
    expect(count('😀😂')).toBe(2);
    expect(count('👍🏽🇮🇳👨‍👩‍👧‍👦')).toBe(3);
    expect(count('❤️❤️❤️')).toBe(3);
    expect(emojiClusters('😀😂')).toEqual(['😀', '😂']);
  });

  it('the clusters join back into exactly the original text (nothing is dropped or rewritten)', () => {
    for (const text of ['😀😂', '👍🏽🇮🇳', '❤️‍🔥🏳️‍🌈', '1️⃣2️⃣']) expect(emojiClusters(text)!.join('')).toBe(text);
  });

  it('ignores whitespace around them but not between them', () => {
    expect(count('  😀  ')).toBe(1);
    expect(count('\n😀\n')).toBe(1);
    expect(count('😀 😂')).toBeNull();
  });
});

describe('not an emoji-only message', () => {
  it.each([
    ['text then an emoji', 'Hello 😀'],
    ['an emoji then text', '😀 Hello'],
    ['text glued to an emoji', 'Hi😀'],
    ['a URL', 'https://example.com'],
    ['a URL with an emoji', '😀 https://example.com'],
    ['only spaces', '   '],
    ['an empty string', ''],
    ['only line breaks', '\n\n'],
    ['plain digits', '123'],
    ['a bare keycap base', '1'],
    ['hash and star', '#*'],
    ['a copyright sign on its own', '©'],
    ['a trademark sign on its own', '™'],
    ['a text-style arrow', '▶'],
    ['a single regional indicator', '🇮'],
    ['a dangling joiner', '😀‍'],
    ['a lone skin tone', '🏽'],
    ['a lone variation selector', '️'],
    ['punctuation', '!!!'],
    ['letters', 'ok'],
    ['non-Latin text', 'नमस्ते'],
  ])('%s', (_name, text) => {
    expect(emojiClusters(text)).toBeNull();
    expect(emojiOnlyStyle(text)).toBeNull();
  });

  it('long text that happens to contain emoji', () => {
    const long = `${'word '.repeat(40)}😀`;
    expect(emojiOnlyStyle(long)).toBeNull();
    expect(emojiOnlyStyle(`😀 ${'lorem ipsum '.repeat(20)} 😂`)).toBeNull();
  });

  it('a symbol that needs the emoji selector only counts with it', () => {
    expect(count('❤')).toBeNull(); // U+2764 alone is the text-style heart
    expect(count('❤️')).toBe(1);
    expect(count('✈')).toBeNull();
    expect(count('✈️')).toBe(1);
  });
});

describe('size', () => {
  it('a single emoji is the largest, and more emoji are drawn smaller so a row never overflows', () => {
    const sizes = [1, 2, 3, 4, 5, 6, 8, 9, 12].map((n) => emojiOnlyStyle('😀'.repeat(n))!.fontSize);
    expect(sizes[0]).toBeGreaterThan(sizes[1]!);
    for (let i = 1; i < sizes.length; i++) expect(sizes[i]).toBeLessThanOrEqual(sizes[i - 1]!);
    // always bigger than ordinary message text (15)
    expect(Math.min(...sizes)).toBeGreaterThan(15);
  });

  it('a row of the most emoji still fits a 320 dp phone on one line', () => {
    const { fontSize } = emojiOnlyStyle('😀'.repeat(MAX_JUMBO_EMOJI))!;
    expect(fontSize * 1.15 * MAX_JUMBO_EMOJI).toBeLessThan(320 + MAX_JUMBO_EMOJI * 8); // wraps gracefully if it must
  });

  it('gives the glyph room so Android does not clip it', () => {
    const s = emojiOnlyStyle('😀')!;
    expect(s.lineHeight).toBeGreaterThanOrEqual(Math.ceil(s.fontSize * 1.2));
  });

  it('a wall of emoji past the limit stays an ordinary message', () => {
    expect(emojiOnlyStyle('😀'.repeat(MAX_JUMBO_EMOJI))).not.toBeNull();
    expect(emojiOnlyStyle('😀'.repeat(MAX_JUMBO_EMOJI + 1))).toBeNull();
  });
});

// Node's Intl.Segmenter is the reference for "what a reader sees as one character". Hermes has no Segmenter, which is
// why the app uses its own parser — so here the two are compared on many sequences.
describe('agrees with the platform grapheme segmenter', () => {
  const segmenter = new (Intl as unknown as { Segmenter: new (l?: string, o?: { granularity: string }) => { segment(s: string): Iterable<{ segment: string }> } }).Segmenter(undefined, { granularity: 'grapheme' });
  const graphemes = (s: string) => [...segmenter.segment(s)].map((x) => x.segment);

  const corpus = [
    '😀', '😂😂', '❤️', '❤️‍🔥', '👍🏽', '👍🏽👍🏿', '🇮🇳', '🇮🇳🇺🇸', '🇮🇳🇺🇸🇬🇧', '👨‍👩‍👧‍👦', '👩🏽‍💻', '🏳️‍🌈', '🏳️‍⚧️',
    '👩🏻‍❤️‍👨🏿', '🧑🏽‍🤝‍🧑🏻', '1️⃣', '1️⃣2️⃣3️⃣', '#️⃣', '🏴󠁧󠁢󠁥󠁮󠁧󠁿', '🏴󠁧󠁢󠁳󠁣󠁴󠁿', '🏃‍♀️', '🤷🏽‍♂️', '🧑‍🚀', '🐻‍❄️', '🐈‍⬛',
    '☝🏽', '✌️✌🏽', '⭐🌟', '🔥💯', '🎉🎂🍰', '🙏🏽🙏🏽🙏🏽', '🫶🫶🏽', '🥹', '🫠', '😶‍🌫️', '👁️‍🗨️', '🧔🏽‍♂️', '🇺🇳', '🚀✨',
  ];

  it.each(corpus)('%s', (text) => {
    expect(emojiClusters(text)).toEqual(graphemes(text));
  });

  it('never splits or merges a cluster differently on mixed runs', () => {
    const run = corpus.join('');
    expect(emojiClusters(run)).toEqual(graphemes(run));
  });
});
