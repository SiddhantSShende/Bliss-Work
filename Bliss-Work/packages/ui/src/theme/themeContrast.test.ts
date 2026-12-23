/**
 * Readability of the accent-filled buttons — Complete, Acknowledge, the primary
 * Button and every other `bg-accent text-accent-fg` surface — in every preset and
 * in Light and Dark, read straight from theme.css so a changed token cannot slip
 * through unmeasured.
 *
 * ONE RULE for every theme: `--color-accent-fg` is `readableForeground(accent)` —
 * black or white by luminance, whichever contrasts more. Custom themes have always
 * computed it at runtime (customTheme.ts); the presets are static CSS, so their
 * values are written out by hand and THIS FILE is what keeps them equal to the
 * function. A preset whose foreground was tuned by eye (white on Teal was 2.43:1)
 * fails here, and so does a new family added to themes.ts without the right value.
 * Nothing is exempt: there is no exception list.
 */
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { readableForeground } from "./customTheme";
import { THEMES } from "./themes";

const CSS = readFileSync(new URL("../theme.css", import.meta.url), "utf8");

/** `--token: value;` declarations of the block opened by exactly `selector`. */
function tokens(selector: string): Record<string, string> {
  const escaped = selector.replace(/[.@]/g, "\\$&");
  const block = CSS.match(new RegExp(`(?:^|\\n)${escaped}\\s*\\{([^}]*)\\}`))?.[1] ?? "";
  return Object.fromEntries([...block.matchAll(/(--[\w-]+)\s*:\s*([^;]+);/g)].map((m) => [m[1]!, m[2]!.trim()]));
}

/** The cascade for one theme: base (Blue, Light) → .dark → .family → .dark.family. */
function resolve(family: string | null, dark: boolean): Record<string, string> {
  return {
    ...tokens("@theme"),
    ...(dark ? tokens(".dark") : {}),
    ...(family ? tokens(`.${family}`) : {}),
    ...(family && dark ? tokens(`.dark.${family}`) : {}),
  };
}

function linear(hex: string): [number, number, number] {
  return [1, 3, 5].map((i) => {
    const c = parseInt(hex.slice(i, i + 2), 16) / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  }) as [number, number, number];
}
const luminance = ([r, g, b]: number[]) => 0.2126 * r! + 0.7152 * g! + 0.0722 * b!;
function contrast(a: string, b: string): number {
  const [hi, lo] = [luminance(linear(a)), luminance(linear(b))].sort((x, y) => y - x);
  return (hi! + 0.05) / (lo! + 0.05);
}

const WHITE = "#ffffff";
const BLACK = "#000000";

/** Every selectable family, straight from themes.ts — a family added there is covered without editing this file. */
const COMBOS = THEMES.flatMap((theme) => {
  const family = theme.classes.find((c) => c !== "light" && c !== "dark") ?? null;
  return [false, true].map((dark) => ({ id: `${theme.id}${dark ? "-dark" : ""}`, name: theme.id, family, dark }));
});

/**
 * Hover swaps the background for the preset's own `--color-accent-strong`, a colour
 * fixed by the theme, so the text on it is whatever the rule picked for the accent.
 * Blue + Purple (light) and Lime (light) darken on hover, which is the wrong way
 * for black text: 3.34:1 and 4.21:1, under the 4.5:1 of the resting state. 3:1 —
 * WCAG's minimum for a UI component's states — is the floor asserted here; getting
 * those two to 4.5:1 means choosing a different hover shade, i.e. changing a
 * preset's colour, which is a separate decision.
 */
const HOVER_FLOOR = 3;

describe("every theme", () => {
  it("covers all six families in both modes", () => {
    expect(COMBOS).toHaveLength(12);
  });
});

describe.each(COMBOS)("$id", ({ family, dark }) => {
  const t = resolve(family, dark);
  const accent = t["--color-accent"]!;
  const fg = t["--color-accent-fg"]!;

  it("defines every accent token as a #rrggbb colour", () => {
    for (const name of ["--color-accent", "--color-accent-strong", "--color-accent-fg"]) {
      expect(t[name], name).toMatch(/^#[\da-f]{6}$/i);
    }
  });

  it("uses the same contrast-aware foreground as a Custom theme would for this accent", () => {
    expect(fg.toLowerCase()).toBe(readableForeground(accent));
  });

  it("meets WCAG AA (4.5:1) for the button text at rest", () => {
    expect(contrast(accent, fg)).toBeGreaterThanOrEqual(4.5);
  });

  it("stays legible on hover", () => {
    expect(contrast(t["--color-accent-strong"]!, fg)).toBeGreaterThanOrEqual(HOVER_FLOOR);
  });
});

/** The presets that used to fall short, and the ones the rule left alone — pinned so a change is deliberate. */
describe("the formerly insufficient presets", () => {
  const resting = (family: string | null, dark: boolean) => {
    const t = resolve(family, dark);
    return { fg: t["--color-accent-fg"]!.toLowerCase(), ratio: contrast(t["--color-accent"]!, t["--color-accent-fg"]!) };
  };

  it.each([
    ["Teal", "teal", 8], //            was 2.43:1 with white
    ["Lime", "lime", 6], //            was 3.09:1 with white
    ["Blue + Purple", "bluePurple", 4.6], // was 4.47:1 with white — the DEFAULT theme
  ])("%s (light) now takes black text", (_name, family, atLeast) => {
    const r = resting(family, false);
    expect(r.fg).toBe(BLACK);
    expect(r.ratio).toBeGreaterThanOrEqual(atLeast);
  });

  it.each([
    ["Blue", null],
    ["Red / Rose", "rose"],
    ["Purple", "purple"],
  ])("%s (light) keeps white text — the rule already picks it", (_name, family) => {
    expect(resting(family, false).fg).toBe(WHITE);
  });

  it.each([null, "bluePurple", "rose", "purple", "teal", "lime"])("dark %s takes black text", (family) => {
    expect(resting(family, true).fg).toBe(BLACK);
  });
});

/* ─────────────────────────────────────────────────────────────────────────────
   Text and UI-component contrast beyond the accent button (WCAG 1.4.3 / 1.4.11).

   Every pair below is one a primitive or call site actually renders, for every
   shipped family in both modes. A token edit that drops any of them under its
   floor fails here. MEASURED ON THE TOKENS ONLY: this does not see a one-off
   `text-white` on an arbitrary background, a gradient, an image, or a Custom
   theme's own colours (those are the user's pick). See docs/ACCESSIBILITY_REMEDIATION.md.
   ───────────────────────────────────────────────────────────────────────────── */

type Rgb = [number, number, number]; // linear-light 0..1

function oklchToLinear(L: number, C: number, hDeg: number): Rgb {
  const a = C * Math.cos((hDeg * Math.PI) / 180);
  const b = C * Math.sin((hDeg * Math.PI) / 180);
  const l = (L + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const m = (L - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const s = (L - 0.0894841775 * a - 1.291485548 * b) ** 3;
  const clamp = (x: number) => Math.min(1, Math.max(0, x));
  return [
    clamp(4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s),
    clamp(-1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s),
    clamp(-0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s),
  ];
}

/** A token value → linear RGB. Handles #rrggbb, oklch(L C H) and var(--other) (resolved in the same cascade). */
function colour(t: Record<string, string>, token: string): Rgb {
  let v = t[token];
  for (let hops = 0; v?.startsWith("var("); hops++) {
    if (hops > 4) throw new Error(`${token}: var() loop`);
    v = t[v.slice(4, -1).trim()];
  }
  if (!v) throw new Error(`${token} is not defined`);
  if (v.startsWith("#")) return linear(v);
  const m = v.match(/^oklch\(\s*([\d.]+)\s+([\d.]+)\s+([\d.]+)\s*\)$/);
  if (!m) throw new Error(`${token}: unsupported value ${v}`);
  return oklchToLinear(Number(m[1]), Number(m[2]), Number(m[3]));
}

const encode = (c: number) => (c <= 0.0031308 ? 12.92 * c : 1.055 * c ** (1 / 2.4) - 0.055);
const decode = (c: number) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
/** `fg` at `alpha` over `bg`, blended in sRGB the way the browser composites `bg-x/12`. */
const over = (fg: Rgb, bg: Rgb, alpha: number): Rgb =>
  fg.map((c, i) => decode(encode(c) * alpha + encode(bg[i]!) * (1 - alpha))) as Rgb;
const ratio = (a: Rgb, b: Rgb): number => {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (hi! + 0.05) / (lo! + 0.05);
};
const WHITE_RGB: Rgb = [1, 1, 1];

describe.each(COMBOS)("$id text and control contrast", ({ family, dark }) => {
  const t = resolve(family, dark);
  const c = (token: string) => colour(t, token);
  const grounds = ["--color-surface", "--color-surface-2", "--color-bg"] as const;

  it.each([...grounds, "--color-bubble-sent"] as const)("muted text (and placeholders, which use it at full strength) reads on %s: 4.5:1", (g) => {
    expect(ratio(c("--color-muted"), c(g))).toBeGreaterThanOrEqual(4.5);
  });

  it.each([...grounds, "--color-accent-soft"] as const)("accent as text (accent-ink) reads on %s: 4.5:1", (g) => {
    expect(ratio(c("--color-accent-ink"), c(g))).toBeGreaterThanOrEqual(4.5);
  });

  it.each(["success", "warning", "danger"] as const)("%s as text reads on every ground and on its own badge tint: 4.5:1", (k) => {
    const colourRgb = c(`--color-${k}`);
    for (const g of grounds) {
      expect(ratio(colourRgb, c(g)), `${k} on ${g}`).toBeGreaterThanOrEqual(4.5);
      const tint = k === "warning" ? 0.15 : 0.12; // Badge in primitives.tsx: bg-success/12, bg-warning/15, bg-danger/12
      expect(ratio(colourRgb, over(colourRgb, c(g), tint)), `${k} on its tint over ${g}`).toBeGreaterThanOrEqual(4.5);
    }
  });

  it.each(["success", "danger"] as const)("button text on a %s fill (Button.tsx) is 4.5:1", (k) => {
    expect(ratio(c(`--color-${k}-fg`), c(`--color-${k}`))).toBeGreaterThanOrEqual(4.5);
  });

  it.each(grounds)("the form-control boundary (border-strong) is 3:1 on %s (1.4.11)", (g) => {
    expect(ratio(c("--color-border-strong"), c(g))).toBeGreaterThanOrEqual(3);
  });

  it.each(grounds)("the focus ring (accent-ink) is 3:1 on %s (2.4.11/1.4.11)", (g) => {
    expect(ratio(c("--color-accent-ink"), c(g))).toBeGreaterThanOrEqual(3);
  });
});

describe("the contrast measurement itself", () => {
  it("reproduces the audited failures on the ORIGINAL light tokens, so a pass above is meaningful", () => {
    // Values from before this change (a11y_windows.md): success 2.50, warning 1.90, danger 4.04 on white.
    expect(ratio(oklchToLinear(0.7, 0.15, 158), WHITE_RGB)).toBeCloseTo(2.5, 1);
    expect(ratio(oklchToLinear(0.8, 0.15, 80), WHITE_RGB)).toBeCloseTo(1.9, 1);
    expect(ratio(oklchToLinear(0.62, 0.21, 25), WHITE_RGB)).toBeCloseTo(4.04, 1);
  });
});
