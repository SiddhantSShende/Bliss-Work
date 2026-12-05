// Guards the crawler posture of the web shell: index.html + robots.txt + nginx.
// The edge header (infra/caddy) is covered by BLISSWORK_SEO/SEO_VERIFICATION_REPORT.md, not here.
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const read = (rel: string) => readFileSync(fileURLToPath(new URL(rel, import.meta.url)), "utf8");
const html = read("../index.html");
const robots = read("../public/robots.txt");
const nginx = read("../../../infra/nginx/default.conf");

/** Attribute map of every <meta …> in the document, comments removed first. */
function metas(doc: string): Record<string, string>[] {
  const bare = doc.replace(/<!--[\s\S]*?-->/g, "");
  return [...bare.matchAll(/<meta\b([^>]*?)\/?>/gi)].map((m) =>
    Object.fromEntries([...m[1]!.matchAll(/([\w:-]+)\s*=\s*"([^"]*)"/g)].map((a) => [a[1]!.toLowerCase(), a[2]!])),
  );
}

describe("index.html", () => {
  const tags = metas(html);
  const byName = (n: string) => tags.find((t) => t.name === n);
  const byProp = (p: string) => tags.find((t) => t.property === p);

  it("is noindex, nofollow", () => {
    expect(byName("robots")?.content).toBe("noindex, nofollow");
  });

  it("has a generic description that names no tenant data", () => {
    const d = byName("description")?.content ?? "";
    expect(d.length).toBeGreaterThan(40);
    expect(d.length).toBeLessThanOrEqual(160);
    expect(byProp("og:description")?.content).toBe(d);
  });

  it("carries no canonical, og:url or og:image (every route is noindex; a URL could hold a token)", () => {
    expect(html.replace(/<!--[\s\S]*?-->/g, "")).not.toMatch(/rel\s*=\s*"canonical"/i);
    expect(byProp("og:url")).toBeUndefined();
    expect(byProp("og:image")).toBeUndefined();
  });

  it("keeps lang, charset, viewport and a single <title>", () => {
    expect(html).toMatch(/<html lang="en">/);
    expect(tags.some((t) => "charset" in t)).toBe(true);
    expect(byName("viewport")?.content).toContain("width=device-width");
    expect(html.match(/<title>/g)).toHaveLength(1);
  });

  it("has no structured data (there is no public page for it to describe)", () => {
    expect(html).not.toContain("application/ld+json");
  });
});

describe("robots.txt", () => {
  const lines = robots
    .split("\n")
    .map((l) => l.replace(/#.*/, "").trim())
    .filter(Boolean);

  it("does not block the whole site (a blocked page can never show its noindex)", () => {
    expect(lines).not.toContain("Disallow: /");
  });

  it("keeps crawlers off the machine surface only", () => {
    expect(lines).toEqual(["User-agent: *", "Disallow: /api/", "Disallow: /downloads/"]);
  });

  it("declares no sitemap, because there is nothing public to list", () => {
    expect(robots.toLowerCase()).not.toContain("sitemap:");
  });
});

describe("nginx default.conf", () => {
  it("answers /robots.txt from the file and /sitemap.xml with a real 404, never the SPA shell", () => {
    expect(nginx).toMatch(/location = \/robots\.txt \{[^}]*try_files \/robots\.txt =404;/s);
    expect(nginx).toMatch(/location = \/sitemap\.xml \{[^}]*return 404;/s);
  });
});
