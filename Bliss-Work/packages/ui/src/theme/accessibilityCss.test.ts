/**
 * Static checks of theme.css's accessibility layer: Windows High Contrast (forced-colors) and reduced motion.
 * These prove the rules EXIST and say what they should; they cannot prove how Windows renders them — that is the
 * manual contrast-theme pass in docs/ACCESSIBILITY_REMEDIATION.md.
 */
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const CSS = readFileSync(new URL("../theme.css", import.meta.url), "utf8");

/** Body of the first `@media (<query>) { ... }` block, brace-balanced. */
function mediaBlock(query: string): string {
  const start = CSS.indexOf(`@media (${query})`);
  if (start < 0) return "";
  let depth = 0;
  for (let i = CSS.indexOf("{", start); i < CSS.length; i++) {
    if (CSS[i] === "{") depth++;
    else if (CSS[i] === "}" && --depth === 0) return CSS.slice(CSS.indexOf("{", start) + 1, i);
  }
  return "";
}

describe("forced-colors (Windows High Contrast)", () => {
  const block = mediaBlock("forced-colors: active");

  it("has a forced-colors block", () => {
    expect(block.length).toBeGreaterThan(100);
  });

  it("draws a real outline on every :focus-visible, in a system colour (box-shadow rings are dropped in this mode)", () => {
    expect(block).toMatch(/:focus-visible\s*\{[^}]*outline:\s*2px solid Highlight/);
    expect(block).toMatch(/:focus-visible\s*\{[^}]*outline-offset/);
  });

  it("flattens gradient buttons and gives them an edge, since background-image is not recoloured", () => {
    expect(block).toMatch(/bg-gradient-to[\s\S]*background-image:\s*none/);
    expect(block).toMatch(/border:\s*1px solid ButtonBorder/);
  });

  it("flattens the decorative mesh/glass backdrops and hides their orbs", () => {
    expect(block).toMatch(/\.glass[\s\S]*\.brand-mesh[\s\S]*background-image:\s*none/);
    expect(block).toMatch(/::before[\s\S]*display:\s*none/);
  });

  it("maps fill-only state (selected, pressed, current, checked switch) to Highlight/HighlightText", () => {
    expect(block).toMatch(/\[aria-selected="true"\][\s\S]*\[aria-pressed="true"\][\s\S]*\[aria-current="page"\][\s\S]*\[role="switch"\]\[aria-checked="true"\]/);
    expect(block).toMatch(/background-color:\s*Highlight/);
    expect(block).toMatch(/color:\s*HighlightText/);
  });

  it("keeps chart SVG fills/strokes (they carry the data) and styles disabled with GrayText", () => {
    expect(block).toMatch(/svg\[role="img"\]\s*\{[^}]*forced-color-adjust:\s*none/);
    expect(block).toMatch(/color:\s*GrayText/);
  });

  it("uses only system colour keywords inside the block (no hard-coded palette that High Contrast users cannot override)", () => {
    const withoutComments = block.replace(/\/\*[\s\S]*?\*\//g, "");
    expect(withoutComments).not.toMatch(/#[0-9a-f]{3,8}\b|rgba?\(|oklch\(|var\(--color/i);
  });
});

describe("reduced motion", () => {
  const block = mediaBlock("prefers-reduced-motion: reduce");
  it("switches off the Tailwind pulse/ping/bounce utilities", () => {
    // the first reduced-motion block in the file belongs to the meeting mesh; find the utilities one
    const all = [...CSS.matchAll(/@media \(prefers-reduced-motion: reduce\)\s*\{([\s\S]*?\n\})/g)].map((m) => m[1]!);
    expect(all.some((b) => /\.animate-pulse[\s\S]*\.animate-ping[\s\S]*\.animate-bounce[\s\S]*animation:\s*none/.test(b))).toBe(true);
    expect(block.length).toBeGreaterThan(0);
  });
  it("still guards the decorative keyframe animations (mesh, hero, entrances)", () => {
    expect(CSS).toMatch(/\.brand-mesh::before, \.brand-mesh::after \{ animation: none; \}/);
    expect(CSS).toMatch(/\.animate-fade-up, \.animate-fade-in, \.animate-quote \{ animation: none; \}/);
  });
});

describe("the focus pattern is available as Tailwind utilities", () => {
  it("defines the tokens the focus/text utilities read", () => {
    for (const token of ["--color-accent-ink", "--color-border-strong", "--color-danger-fg", "--color-success-fg"]) {
      expect(CSS, token).toContain(`${token}:`);
    }
  });
});
