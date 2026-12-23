/**
 * Source scanning helpers for the accessibility guard tests (a11ySourceGuards.test.ts).
 *
 * There is no axe / jsx-a11y in this repo and none may be added, so the most MECHANICAL rules are
 * enforced by reading the TSX source. This is deliberately a heuristic scan, not a parser: it finds JSX
 * opening tags by balancing `{}` and stops at the first top-level `>`. It cannot see props supplied
 * through a spread, a wrapper that renders the label elsewhere, or anything decided at runtime — those
 * are listed in the tests' allowlists with a reason, and real behaviour is covered by rendering tests.
 */
import { readdirSync, readFileSync, statSync } from "node:fs";
import { existsSync } from "node:fs";
import { join, relative, resolve } from "node:path";

/** …/Bliss-Work/Bliss-Work (the app root, parent of packages/). Vitest runs with cwd = packages/app (or the app root). */
export const APP_ROOT = [resolve(process.cwd(), "../.."), process.cwd()].find((d) => existsSync(join(d, "packages/ui/src"))) ?? resolve(process.cwd(), "../..");

const SKIP_DIRS = new Set(["node_modules", "out", "dist", "build", ".turbo"]);

export interface SourceFile {
  /** Path relative to APP_ROOT, forward slashes. */
  path: string;
  text: string;
}

function walk(dir: string, into: string[]): void {
  for (const name of readdirSync(dir)) {
    if (SKIP_DIRS.has(name)) continue;
    const full = join(dir, name);
    if (statSync(full).isDirectory()) walk(full, into);
    else into.push(full);
  }
}

/** Every non-test .tsx under the UI package, the app package and the two shells' renderers. */
export function productionTsx(): SourceFile[] {
  const files: string[] = [];
  for (const dir of ["packages/ui/src", "packages/app/src", "apps/web/src", "apps/desktop/src/renderer"]) {
    try {
      walk(join(APP_ROOT, dir), files);
    } catch {
      /* a shell that is not present in this checkout */
    }
  }
  return files
    .filter((f) => f.endsWith(".tsx") && !/\.test\.tsx$/.test(f))
    .map((f) => ({ path: relative(APP_ROOT, f).split("\\").join("/"), text: readFileSync(f, "utf8") }));
}

export function readApp(path: string): string {
  return readFileSync(join(APP_ROOT, path), "utf8");
}

export interface Tag {
  name: string;
  /** The whole opening tag, `<name ... >` or `<name ... />`. */
  text: string;
  /** 1-based line of the `<`. */
  line: number;
  /** Offset just past the closing `>`. */
  end: number;
  selfClosing: boolean;
}

/** Opening tags whose name matches `names` (regex source, matched against the whole name). */
export function openingTags(text: string, names: string): Tag[] {
  const out: Tag[] = [];
  const start = new RegExp(`<(${names})(?=[\\s/>])`, "g");
  for (let m = start.exec(text); m; m = start.exec(text)) {
    let i = m.index + m[0].length;
    let depth = 0;
    let quote: string | null = null;
    for (; i < text.length; i++) {
      const c = text[i]!;
      if (quote) {
        if (c === quote && text[i - 1] !== "\\") quote = null;
        continue;
      }
      if (depth > 0 && c === "/" && text[i + 1] === "/") {
        i = text.indexOf("\n", i) - 1;
        if (i < 0) break;
        continue;
      }
      if (depth > 0 && c === "/" && text[i + 1] === "*") {
        i = text.indexOf("*/", i + 2) + 1;
        if (i <= 0) break;
        continue;
      }
      if (depth > 0 && (c === '"' || c === "'" || c === "`")) {
        quote = c;
        continue;
      }
      if (c === "{") depth++;
      else if (c === "}") depth--;
      else if (c === ">" && depth === 0) break;
    }
    const tagText = text.slice(m.index, i + 1);
    out.push({
      name: m[1]!,
      text: tagText,
      line: text.slice(0, m.index).split("\n").length,
      end: i + 1,
      selfClosing: tagText.endsWith("/>"),
    });
  }
  return out;
}

/** `{...}` expression following `prop=` inside a tag, or the quoted string value. */
export function propValue(tag: string, prop: string): string | null {
  const m = new RegExp(`(?:^|\\s)${prop}=`).exec(tag);
  if (!m) return null;
  let i = m.index + m[0].length;
  const open = tag[i];
  if (open === '"' || open === "'") return tag.slice(i + 1, tag.indexOf(open, i + 1));
  if (open !== "{") return null;
  let depth = 0;
  const from = i;
  for (; i < tag.length; i++) {
    if (tag[i] === "{") depth++;
    else if (tag[i] === "}" && --depth === 0) return tag.slice(from + 1, i);
  }
  return null;
}

export const hasProp = (tag: string, prop: string): boolean => new RegExp(`(?:^|\\s)${prop}(?=[=\\s/>])`).test(tag);
