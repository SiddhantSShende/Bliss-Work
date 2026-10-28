/**
 * Detecting an "emoji-only" chat message and choosing how large to draw it.
 *
 * Why not a regular expression: a single emoji can be one code point (😀), a base plus a variation selector (❤️),
 * a base plus a skin tone (👍🏽), two regional indicators (🇮🇳), a keycap (1️⃣), a tag sequence (the England flag) or
 * up to seven emoji joined by zero-width joiners (👨‍👩‍👧‍👦). A pattern that accepts all of those, and rejects "©" or
 * "1" or "Hello 😀", is long and fragile — and the app's JavaScript engine (Hermes) has no `Intl.Segmenter` and only
 * partial Unicode property escapes. So this walks the code points once and recognises emoji sequences (UTS #51)
 * explicitly. Nothing here changes the message text: it only answers "is this all emoji, and how many?".
 */

type Range = readonly [number, number];

/** Extended_Pictographic (emoji-data.txt): everything that can be an emoji, with or without a variation selector. */
const PICTOGRAPHIC: readonly Range[] = [
  [0x00a9, 0x00a9], [0x00ae, 0x00ae], [0x203c, 0x203c], [0x2049, 0x2049], [0x2122, 0x2122], [0x2139, 0x2139],
  [0x2194, 0x2199], [0x21a9, 0x21aa], [0x231a, 0x231b], [0x2328, 0x2328], [0x2388, 0x2388], [0x23cf, 0x23cf],
  [0x23e9, 0x23f3], [0x23f8, 0x23fa], [0x24c2, 0x24c2], [0x25aa, 0x25ab], [0x25b6, 0x25b6], [0x25c0, 0x25c0],
  [0x25fb, 0x25fe], [0x2600, 0x2605], [0x2607, 0x2612], [0x2614, 0x2685], [0x2690, 0x2705], [0x2708, 0x2712],
  [0x2714, 0x2714], [0x2716, 0x2716], [0x271d, 0x271d], [0x2721, 0x2721], [0x2728, 0x2728], [0x2733, 0x2734],
  [0x2744, 0x2744], [0x2747, 0x2747], [0x274c, 0x274c], [0x274e, 0x274e], [0x2753, 0x2755], [0x2757, 0x2757],
  [0x2763, 0x2767], [0x2795, 0x2797], [0x27a1, 0x27a1], [0x27b0, 0x27b0], [0x27bf, 0x27bf], [0x2934, 0x2935],
  [0x2b05, 0x2b07], [0x2b1b, 0x2b1c], [0x2b50, 0x2b50], [0x2b55, 0x2b55], [0x3030, 0x3030], [0x303d, 0x303d],
  [0x3297, 0x3297], [0x3299, 0x3299], [0x1f000, 0x1f0ff], [0x1f10d, 0x1f10f], [0x1f12f, 0x1f12f],
  [0x1f16c, 0x1f171], [0x1f17e, 0x1f17f], [0x1f18e, 0x1f18e], [0x1f191, 0x1f19a], [0x1f1ad, 0x1f1e5],
  [0x1f201, 0x1f20f], [0x1f21a, 0x1f21a], [0x1f22f, 0x1f22f], [0x1f232, 0x1f23a], [0x1f23c, 0x1f23f],
  [0x1f249, 0x1f3fa], [0x1f400, 0x1f53d], [0x1f546, 0x1f64f], [0x1f680, 0x1f6ff], [0x1f774, 0x1f77f],
  [0x1f7d5, 0x1f7ff], [0x1f80c, 0x1f80f], [0x1f848, 0x1f84f], [0x1f85a, 0x1f85f], [0x1f888, 0x1f88f],
  [0x1f8ae, 0x1f8ff], [0x1f90c, 0x1f93a], [0x1f93c, 0x1f945], [0x1f947, 0x1faff], [0x1fc00, 0x1fffd],
];

/** Emoji_Presentation (emoji-data.txt): drawn as a colour emoji WITHOUT a variation selector. Anything else in
 *  PICTOGRAPHIC (©, ™, ▶, ❤, ✈ …) is text by default and counts as an emoji only when followed by U+FE0F. */
const EMOJI_BY_DEFAULT: readonly Range[] = [
  [0x231a, 0x231b], [0x23e9, 0x23ec], [0x23f0, 0x23f0], [0x23f3, 0x23f3], [0x25fd, 0x25fe], [0x2614, 0x2615],
  [0x2648, 0x2653], [0x267f, 0x267f], [0x2693, 0x2693], [0x26a1, 0x26a1], [0x26aa, 0x26ab], [0x26bd, 0x26be],
  [0x26c4, 0x26c5], [0x26ce, 0x26ce], [0x26d4, 0x26d4], [0x26ea, 0x26ea], [0x26f2, 0x26f3], [0x26f5, 0x26f5],
  [0x26fa, 0x26fa], [0x26fd, 0x26fd], [0x2705, 0x2705], [0x270a, 0x270b], [0x2728, 0x2728], [0x274c, 0x274c],
  [0x274e, 0x274e], [0x2753, 0x2755], [0x2757, 0x2757], [0x2795, 0x2797], [0x27b0, 0x27b0], [0x27bf, 0x27bf],
  [0x2b1b, 0x2b1c], [0x2b50, 0x2b50], [0x2b55, 0x2b55],
  [0x1f004, 0x1f004], [0x1f0cf, 0x1f0cf], [0x1f18e, 0x1f18e], [0x1f191, 0x1f19a], [0x1f201, 0x1f201],
  [0x1f21a, 0x1f21a], [0x1f22f, 0x1f22f], [0x1f232, 0x1f236], [0x1f238, 0x1f23a], [0x1f250, 0x1f251],
  [0x1f300, 0x1f320], [0x1f32d, 0x1f335], [0x1f337, 0x1f37c], [0x1f37e, 0x1f393], [0x1f3a0, 0x1f3ca],
  [0x1f3cf, 0x1f3d3], [0x1f3e0, 0x1f3f0], [0x1f3f4, 0x1f3f4], [0x1f3f8, 0x1f43e], [0x1f440, 0x1f440],
  [0x1f442, 0x1f4fc], [0x1f4ff, 0x1f53d], [0x1f54b, 0x1f54e], [0x1f550, 0x1f567], [0x1f57a, 0x1f57a],
  [0x1f595, 0x1f596], [0x1f5a4, 0x1f5a4], [0x1f5fb, 0x1f64f], [0x1f680, 0x1f6c5], [0x1f6cc, 0x1f6cc],
  [0x1f6d0, 0x1f6d2], [0x1f6d5, 0x1f6d7], [0x1f6dc, 0x1f6df], [0x1f6eb, 0x1f6ec], [0x1f6f4, 0x1f6fc],
  [0x1f7e0, 0x1f7eb], [0x1f7f0, 0x1f7f0],
  // The emoji blocks added in recent Unicode versions are all colour emoji: accept new ones without a table update.
  [0x1f90c, 0x1f93a], [0x1f93c, 0x1f945], [0x1f947, 0x1faff],
];

const inRanges = (cp: number, ranges: readonly Range[]): boolean => {
  // Short tables; a linear scan is clear and fast enough for a few dozen code points per message.
  for (const [lo, hi] of ranges) {
    if (cp < lo) return false; // tables are sorted
    if (cp <= hi) return true;
  }
  return false;
};

const ZWJ = 0x200d;
const VS16 = 0xfe0f; // emoji presentation selector
const KEYCAP = 0x20e3;
const isSkinTone = (cp: number) => cp >= 0x1f3fb && cp <= 0x1f3ff;
const isRegionalIndicator = (cp: number) => cp >= 0x1f1e6 && cp <= 0x1f1ff;
const isTag = (cp: number) => cp >= 0xe0020 && cp <= 0xe007e;
const TAG_END = 0xe007f;
const isKeycapBase = (cp: number) => cp === 0x23 || cp === 0x2a || (cp >= 0x30 && cp <= 0x39);

/** One emoji element: a pictograph with its optional variation selector, skin tone or tag run. Returns the index
 *  after it, or -1. `afterJoiner`: inside a ZWJ sequence a text-default pictograph is allowed without U+FE0F. */
function element(cps: readonly number[], i: number, afterJoiner: boolean): number {
  const c = cps[i];
  if (c === undefined || !inRanges(c, PICTOGRAPHIC)) return -1;
  let j = i + 1;
  if (cps[j] === VS16) {
    j++;
  } else if (!inRanges(c, EMOJI_BY_DEFAULT) && !afterJoiner && !(cps[j] !== undefined && isSkinTone(cps[j]!))) {
    return -1; // a text-style symbol (©, ™, ▶ …) on its own is not an emoji; with a skin tone (☝🏽) it is
  }
  if (cps[j] !== undefined && isSkinTone(cps[j]!)) j++;
  if (c === 0x1f3f4 && cps[j] !== undefined && isTag(cps[j]!)) {
    // Subdivision flag (England, Scotland, Wales …): a black flag, tag letters, then the cancel tag.
    let k = j;
    while (cps[k] !== undefined && isTag(cps[k]!)) k++;
    if (cps[k] === TAG_END) j = k + 1;
  }
  return j;
}

/** The index after the emoji cluster starting at `i`, or -1 if none starts there. */
function clusterEnd(cps: readonly number[], i: number): number {
  const c = cps[i];
  if (c === undefined) return -1;
  if (isRegionalIndicator(c)) return cps[i + 1] !== undefined && isRegionalIndicator(cps[i + 1]!) ? i + 2 : -1; // a flag
  if (isKeycapBase(c)) {
    const j = cps[i + 1] === VS16 ? i + 2 : i + 1;
    return cps[j] === KEYCAP ? j + 1 : -1; // 1️⃣ — a bare digit is just text
  }
  let end = element(cps, i, false);
  if (end < 0) return -1;
  while (cps[end] === ZWJ) {
    const next = element(cps, end + 1, true);
    if (next < 0) break; // a dangling joiner is not part of the sequence
    end = next;
  }
  return end;
}

const isWhitespace = (cp: number) => cp === 0x20 || cp === 0x09 || cp === 0x0a || cp === 0x0d || cp === 0xa0 || cp === 0x2003 || cp === 0x3000;

/**
 * Every emoji in `text` as separate clusters, or `null` if the text is not purely emoji. Leading and trailing
 * whitespace is ignored; whitespace-only, empty, or anything containing other characters (letters, digits, URLs,
 * punctuation, whitespace BETWEEN emoji) is `null`.
 */
export function emojiClusters(text: string): string[] | null {
  const cps: number[] = [];
  for (const ch of text) cps.push(ch.codePointAt(0)!);
  let start = 0;
  let stop = cps.length;
  while (start < stop && isWhitespace(cps[start]!)) start++;
  while (stop > start && isWhitespace(cps[stop - 1]!)) stop--;
  if (start === stop) return null;
  const body = cps.slice(start, stop);
  const out: string[] = [];
  let i = 0;
  while (i < body.length) {
    const end = clusterEnd(body, i);
    if (end < 0) return null;
    out.push(String.fromCodePoint(...body.slice(i, end)));
    i = end;
  }
  return out;
}

/** How an emoji-only message is drawn. */
export interface EmojiStyle {
  /** Number of emoji (grapheme clusters). */
  count: number;
  fontSize: number;
  /** Tall enough that Android does not clip the glyph's top or bottom. */
  lineHeight: number;
}

/** Size by how many there are: one is big, a few are smaller, so a row of them never overflows a phone screen. */
const SIZES: readonly (readonly [maxCount: number, fontSize: number])[] = [
  [1, 64],
  [2, 48],
  [3, 40],
  [4, 34],
  [5, 30],
  [8, 26],
  [12, 22],
];

/** More emoji than this is a wall of emoji, not a reaction: it stays an ordinary message. */
export const MAX_JUMBO_EMOJI = 12;

/** The large style for an emoji-only message, or `null` when it should be an ordinary text bubble. */
export function emojiOnlyStyle(body: string): EmojiStyle | null {
  const clusters = emojiClusters(body);
  if (!clusters || clusters.length > MAX_JUMBO_EMOJI) return null;
  const count = clusters.length;
  const fontSize = SIZES.find(([max]) => count <= max)![1];
  return { count, fontSize, lineHeight: Math.round(fontSize * 1.25) };
}
