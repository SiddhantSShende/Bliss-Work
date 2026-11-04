#!/usr/bin/env node
// Opens each packaged app.asar and fails the release if the files the app boots
// from are not actually inside it. A build can package, hash and pass the fuse
// check and still open to a black window if the renderer entry or one of the
// assets it references is missing from the asar, or is referenced by an
// absolute path (which resolves against the filesystem root under file://).
//   usage: node scripts/check-packaged-renderer.mjs apps/desktop/release
import { existsSync } from "node:fs";
import { join, posix } from "node:path";
import { createRequire } from "node:module";

const asar = createRequire(import.meta.url)("@electron/asar");

const dir = process.argv[2];
if (!dir) {
  console.error("usage: check-packaged-renderer.mjs <release-dir>");
  process.exit(2);
}
const archives = ["win-unpacked", "linux-unpacked"]
  .map((d) => join(dir, d, "resources", "app.asar"))
  .filter(existsSync);
if (archives.length === 0) {
  console.error(`✗ no app.asar found under ${dir}`);
  process.exit(1);
}

const RENDERER = "/out/renderer";
let failed = false;
const fail = (archive, msg) => {
  console.error(`✗ ${archive}: ${msg}`);
  failed = true;
};

for (const archive of archives) {
  const files = new Set(asar.listPackage(archive, {}).map((f) => f.replace(/\\/g, "/")));
  if (!files.has("/package.json")) {
    fail(archive, "missing /package.json");
    continue;
  }
  const main = JSON.parse(asar.extractFile(archive, "package.json").toString()).main;
  const required = [`/${main}`, "/out/preload/index.js", `${RENDERER}/index.html`];
  for (const f of required) if (!files.has(f)) fail(archive, `missing ${f}`);

  let pages = 0;
  let refs = 0;
  for (const page of [...files].filter((f) => f.startsWith(`${RENDERER}/`) && f.endsWith(".html"))) {
    pages++;
    const html = asar.extractFile(archive, page.slice(1)).toString();
    for (const [, ref] of html.matchAll(/\b(?:src|href)="([^"]+)"/g)) {
      if (/^(?:[a-z][a-z0-9+.-]*:|#|\/\/)/i.test(ref)) continue; // https:, data:, fragment, protocol-relative
      refs++;
      if (ref.startsWith("/")) {
        fail(archive, `${page} references absolute path "${ref}" — resolves against the filesystem root under file://`);
        continue;
      }
      const target = posix.join(posix.dirname(page), ref.split(/[?#]/)[0]);
      if (!files.has(target)) fail(archive, `${page} references ${ref} but ${target} is not in the asar`);
    }
  }
  if (!failed) console.log(`  ✓ ${archive}: ${pages} renderer page(s), ${refs} local reference(s) resolve; entry points present`);
}
process.exit(failed ? 1 : 0);
