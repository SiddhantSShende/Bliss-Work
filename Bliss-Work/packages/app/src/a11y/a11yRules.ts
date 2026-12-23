/** The mechanical accessibility rules, as pure functions over a source string → 1-based line numbers of violations. */
import { hasProp, openingTags, propValue } from "./sourceScan";

const lineOf = (text: string, index: number) => text.slice(0, index).split("\n").length;
export const matchLines = (text: string, re: RegExp): number[] => [...text.matchAll(re)].map((m) => lineOf(text, m.index!));

/**
 * `outline-none` (no outline in normal mode) in a class string that supplies no focus ring/border of its own.
 * In Windows forced-colours mode the global `:focus-visible` rule in packages/ui/src/theme.css draws the outline.
 */
export function outlineNoneWithoutRing(text: string): number[] {
  const lines: number[] = [];
  for (const m of text.matchAll(/(?<![\w-])(?:[\w-]+:)?outline-none(?![\w-])/g)) {
    const from = Math.max(text.lastIndexOf('"', m.index!), text.lastIndexOf("`", m.index!), text.lastIndexOf("'", m.index!));
    const ends = ['"', "`", "'"].map((q) => text.indexOf(q, m.index!)).filter((i) => i >= 0);
    const chunk = text.slice(from + 1, Math.min(...ends));
    if (!/(?:focus(?:-visible|-within)?:(?:[\w-]+:)?(?:ring|border|outline|shadow|bg|underline|text)|(?<![\w-])ring-)/.test(chunk)) {
      lines.push(lineOf(text, m.index!));
    }
  }
  return lines;
}

export const dimmedPlaceholder = (text: string) => matchLines(text, /placeholder:text-[\w-]+\/\d+/g);
export const bareAccentText = (text: string) => matchLines(text, /(?<![\w-])text-accent(?![-\w])/g);
export const whiteTextOnStatusFill = (text: string) =>
  text.split("\n").flatMap((l, i) =>
    /(?<![\w/-])bg-(danger|success)(?![\w/-])/.test(l) && /(?<![\w-])(?:hover:)?text-white(?![\w-])/.test(l) ? [i + 1] : [],
  );
export const rawStatusTextColour = (text: string) => matchLines(text, /(?<![\w-])text-(?:red|emerald|green|amber)-500(?![\w-])/g);

export const imgWithoutAlt = (text: string) =>
  openingTags(text, "img")
    .filter((t) => !hasProp(t.text, "alt") && !/\{\s*\.\.\./.test(t.text))
    .map((t) => t.line);

export function iconOnlyWithoutName(text: string): number[] {
  const lines: number[] = [];
  for (const tag of openingTags(text, "button|IconButton")) {
    if (/\{\s*\.\.\./.test(tag.text)) continue; // props spread: the name arrives from the caller
    if (hasProp(tag.text, "aria-label") || hasProp(tag.text, "aria-labelledby") || hasProp(tag.text, "title")) continue;
    if (tag.selfClosing) {
      lines.push(tag.line);
      continue;
    }
    const close = text.indexOf(tag.name === "button" ? "</button>" : "</IconButton>", tag.end);
    if (close < 0) continue;
    const inner = text
      .slice(tag.end, close)
      .replace(/\{\/\*[\s\S]*?\*\/\}/g, "")
      .replace(/<[A-Za-z][\w.]*(?:\s[^<>]*?)?\/>/g, "")
      .trim();
    if (inner === "" || tag.name === "IconButton") lines.push(tag.line);
  }
  return lines;
}

/** onClick on a non-interactive element with no role+tabIndex, that is not a stopPropagation shield or presentational. */
export function clickableWithoutKeyboard(text: string): number[] {
  const lines: number[] = [];
  for (const tag of openingTags(text, "div|span|li|td|tr|section|article|p|img|label")) {
    if (!hasProp(tag.text, "onClick")) continue;
    const handler = propValue(tag.text, "onClick") ?? "";
    const roleOk = hasProp(tag.text, "role") && hasProp(tag.text, "tabIndex");
    const shield = /^\s*\(?\s*(?:e|event|ev)\s*\)?\s*=>\s*(?:\{\s*)?(?:e|event|ev)\.stopPropagation\(\)\s*;?\s*(?:\}\s*)?$/.test(handler);
    const presentational = /role="(?:presentation|none)"/.test(tag.text) || /aria-hidden/.test(tag.text);
    // a <label onClick> toggles a real control inside it
    if (roleOk || shield || presentational || tag.name === "label") continue;
    lines.push(tag.line);
  }
  return lines;
}

const LABELLED_BY_WRAPPER = /<(label|Field|L|Row|FormRow|LabeledField)\b[^>]*>(?:(?!<\/(?:label|Field|L|Row|FormRow|LabeledField)>)[\s\S])*$/;
/** A control is named if it has aria-label/labelledby/id, is hidden/file/range, spreads props, or sits inside a label-rendering wrapper. */
export function controlWithoutName(text: string): number[] {
  const lines: number[] = [];
  for (const tag of openingTags(text, "input|textarea|select|Input|Textarea")) {
    if (/type="(?:hidden|file|range)"/.test(tag.text)) continue;
    if (/\{\s*\.\.\./.test(tag.text)) continue;
    if (hasProp(tag.text, "aria-label") || hasProp(tag.text, "aria-labelledby") || hasProp(tag.text, "id")) continue;
    const at = text.indexOf(tag.text);
    const before = text.slice(Math.max(0, at - 1500), at);
    if (LABELLED_BY_WRAPPER.test(before)) continue;
    lines.push(tag.line);
  }
  return lines;
}
