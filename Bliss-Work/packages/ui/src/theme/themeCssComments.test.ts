/**
 * theme.css must not close a comment early.
 *
 * A star immediately followed by a slash inside prose (e.g. a token family
 * written as a name, star, slash) ends the comment there, and the rest of the
 * sentence becomes CSS. lightningcss (Vite's CSS
 * optimiser) then reported "Unexpected token Delim('*')" and "Invalid empty
 * selector", and its error recovery silently dropped real rules from the bundle
 * (`.meeting-surface`, a `.meeting-mesh` rule, `@property --tw-border-spacing-x`).
 * The build still exited 0, so only this check notices it.
 */
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const CSS = readFileSync(new URL("../theme.css", import.meta.url), "utf8");

/** CSS with every comment removed, the way a CSS tokenizer does it. */
const WITHOUT_COMMENTS = CSS.replace(/\/\*[\s\S]*?\*\//g, "");

describe("theme.css comments", () => {
  it("leaves no stray comment delimiter once comments are removed", () => {
    // An early close leaves the real terminator behind as a bare terminator.
    expect(WITHOUT_COMMENTS).not.toContain("*/");
    expect(WITHOUT_COMMENTS).not.toContain("/*");
  });

  it("has balanced braces outside comments", () => {
    const opens = WITHOUT_COMMENTS.split("{").length - 1;
    const closes = WITHOUT_COMMENTS.split("}").length - 1;
    expect(closes).toBe(opens);
  });
});
