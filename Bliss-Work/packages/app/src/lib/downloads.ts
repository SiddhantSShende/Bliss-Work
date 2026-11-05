/**
 * "Get the App" download wiring for the WEB app (communication.rnrtechs.com).
 *
 * The desktop installers are produced by the BlissWork desktop build
 * (apps/desktop, electron-builder) with STABLE, version-less names
 * (BlissWork-windows-x64.exe, …) and hosted on our own VPS — NOT GitHub. They
 * are served through our server at `/downloads/<name>` (nginx location, see
 * infra/nginx/default.conf), so a click downloads straight from
 * communication.rnrtechs.com with no redirect to GitHub.
 *
 * The names are version-less on purpose: the release overwrites them in place,
 * so this file never changes when the desktop app ships. That is also why
 * /downloads is served `Cache-Control: no-cache` (infra/nginx/default.conf) —
 * the URL is stable while the bytes behind it change, so the browser must
 * revalidate or it will hand back a previous release's installer.
 *
 * Publishing is `docker compose --profile desktop up desktop-builder`, which
 * builds Linux + Windows here and writes straight into the served directory.
 * (It used to be .github/workflows/release.yml; that rsynced from a hosted
 * runner and is retired.) macOS still has to be built on a Mac and published
 * with scripts/publish-desktop.sh.
 *
 * To repoint downloads elsewhere (e.g. the marketing site's host or a CDN) set
 * VITE_DOWNLOADS_BASE at build time — nothing else needs to change.
 *
 * ⚠️ KEEP IN SYNC with Bliss-Website/src/config/downloads.ts — the marketing site
 * has a near-identical copy of this config (separate repos, so it can't be
 * shared). Any filename or path change must be made in both, or one of the two
 * "Get the App" buttons starts 404ing.
 */

// `import.meta.env` is Vite's build-time env (statically replaced). packages/app
// is consumed by both the web + electron Vite builds; cast to `any` so this
// compiles without pulling vite/client types into this shared package's tsconfig.
const VITE_ENV = (import.meta as unknown as { env?: Record<string, string | undefined> }).env ?? {};
const RELEASE_BASE = (VITE_ENV.VITE_DOWNLOADS_BASE ?? "/downloads").replace(/\/$/, "");

export type PlatformId = "windows" | "mac" | "linux";

export interface DownloadAsset {
  /** Sub-label, e.g. "Apple Silicon" or "Installer (.exe)". */
  label: string;
  /** File extension shown to the user, e.g. ".dmg". */
  ext: string;
  /** Direct download URL. */
  url: string;
  /** Unsigned/unnotarized testing build — render with an explicit warning. */
  experimental?: boolean;
}

export interface Platform {
  id: PlatformId;
  name: string;
  /** Primary CTA asset (used by the one-click "Download for X"). */
  primary: DownloadAsset;
  /** All available assets (arch / format variants). */
  assets: DownloadAsset[];
}

// `name` and asset `label`s are OS/format names — Windows, macOS, Linux,
// .dmg/.exe/.deb — conventionally kept in their original form rather than
// translated, the same way a product name is. `requirement` (e.g. "Windows
// 10 & 11 · 64-bit") IS a real sentence a reader parses, so it is resolved
// through i18n instead — see `platformRequirement` below and
// GetAppButton.tsx's only call site.
export const PLATFORMS: Record<PlatformId, Platform> = {
  windows: {
    id: "windows",
    name: "Windows",
    primary: { label: "Installer (.exe)", ext: ".exe", url: `${RELEASE_BASE}/BlissWork-windows-x64.exe` },
    assets: [
      { label: "Installer (.exe)", ext: ".exe", url: `${RELEASE_BASE}/BlissWork-windows-x64.exe` },
    ],
  },
  mac: {
    id: "mac",
    name: "macOS",
    primary: { label: "Apple Silicon (.dmg)", ext: ".dmg", url: `${RELEASE_BASE}/BlissWork-mac-arm64.dmg` },
    assets: [
      { label: "Apple Silicon (.dmg)", ext: ".dmg", url: `${RELEASE_BASE}/BlissWork-mac-arm64.dmg` },
      { label: "Intel (.dmg)", ext: ".dmg", url: `${RELEASE_BASE}/BlissWork-mac-x64.dmg` },
      // Unsigned, unnotarized testing builds — see the KEEP IN SYNC header
      // comment above; mirrors Bliss-Website/src/config/downloads.ts. Separate
      // filenames so they never collide with the signed/notarized .dmg assets.
      {
        label: "Apple Silicon — Unsigned Test Build (.zip)",
        ext: ".zip",
        url: `${RELEASE_BASE}/BlissWork-mac-arm64-unsigned-test.zip`,
        experimental: true,
      },
      {
        label: "Intel — Unsigned Test Build (.zip)",
        ext: ".zip",
        url: `${RELEASE_BASE}/BlissWork-mac-x64-unsigned-test.zip`,
        experimental: true,
      },
    ],
  },
  linux: {
    id: "linux",
    name: "Linux",
    primary: { label: "AppImage", ext: ".AppImage", url: `${RELEASE_BASE}/BlissWork-linux-x64.AppImage` },
    assets: [
      { label: "AppImage", ext: ".AppImage", url: `${RELEASE_BASE}/BlissWork-linux-x64.AppImage` },
      { label: "Debian / Ubuntu (.deb)", ext: ".deb", url: `${RELEASE_BASE}/BlissWork-linux-x64.deb` },
    ],
  },
};

export const PLATFORM_ORDER: PlatformId[] = ["windows", "mac", "linux"];

/** Best-effort detection of the visitor's OS to pre-highlight a platform.
 *  Returns null on iOS/Android too (checked first, before the "mac"/"linux"
 *  substring matches those UAs also contain) — there is no mobile app, so
 *  mislabeling an iPhone/Android visitor's "Detected" badge as mac/linux
 *  would be wrong, not just imprecise. Mirrors Bliss-Website's copy of this
 *  function — see this file's "KEEP IN SYNC" header comment. */
export function detectPlatform(): PlatformId | null {
  if (typeof navigator === "undefined") return null;
  const ua = (
    (navigator as Navigator & { userAgentData?: { platform?: string } }).userAgentData?.platform ||
    navigator.userAgent ||
    navigator.platform ||
    ""
  ).toLowerCase();
  if (ua.includes("iphone") || ua.includes("ipad") || ua.includes("android")) return null;
  if (ua.includes("win")) return "windows";
  if (ua.includes("mac")) return "mac";
  if (ua.includes("linux") || ua.includes("x11")) return "linux";
  return null;
}
