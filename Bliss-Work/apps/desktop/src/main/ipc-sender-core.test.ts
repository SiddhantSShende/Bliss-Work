// NOT RUN — NON-PRODUCTION HOST REQUIRED (written source-only on the production VM; never executed).
import { readFileSync, readdirSync } from "node:fs";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { describe, expect, it } from "vitest";
import {
  IPC_CHANNEL_ROLES,
  WINDOW_ROLES,
  allowedRoles,
  evaluateSender,
  isTrustedFrameUrl,
  isWindowRole,
  registerWindowRole,
  roleOf,
  type SenderDeps,
  type WindowRole,
} from "./ipc-sender-core";

const RENDERER = resolve("/app/resources/app.asar/out/renderer");
const fileUrl = (rel: string) => pathToFileURL(join(RENDERER, rel)).href;
const packaged = { rendererDir: RENDERER, devUrl: undefined, allowDevOrigin: false };
const dev = { rendererDir: RENDERER, devUrl: "http://localhost:5173", allowDevOrigin: true };

describe("isTrustedFrameUrl", () => {
  it("trusts our packaged renderer pages, with query and hash", () => {
    expect(isTrustedFrameUrl(fileUrl("index.html"), packaged)).toBe(true);
    expect(isTrustedFrameUrl(fileUrl("sticky.html") + "?id=1#/x", packaged)).toBe(true);
  });
  it.each([
    ["a sibling directory sharing the prefix", pathToFileURL(RENDERER + "-evil/index.html").href],
    ["a path outside the renderer dir", "file:///etc/passwd"],
    ["an encoded traversal out of the renderer dir", pathToFileURL(RENDERER).href + "/%2e%2e/%2e%2e/secret.html"],
    ["the deep-link protocol", "taskboard://open/task/1"],
    ["https content", "https://app.blissworknetwork.com/"],
    ["a data: URL", "data:text/html,<script>1</script>"],
    ["a blob: URL", "blob:https://x/uuid"],
    ["about:blank", "about:blank"],
    ["localhost in a PACKAGED build", "http://localhost:5173/"],
    ["garbage", "not a url"],
    ["empty", ""],
  ])("rejects %s", (_n, url) => {
    expect(isTrustedFrameUrl(url, packaged)).toBe(false);
  });
  it("rejects non-strings", () => {
    expect(isTrustedFrameUrl(undefined, packaged)).toBe(false);
    expect(isTrustedFrameUrl(42, packaged)).toBe(false);
  });
  it("trusts only the exact dev origin, and only when unpackaged", () => {
    expect(isTrustedFrameUrl("http://localhost:5173/sticky.html", dev)).toBe(true);
    expect(isTrustedFrameUrl("http://localhost:51730/", dev)).toBe(false); // prefix lookalike
    expect(isTrustedFrameUrl("http://localhost:5173/", { ...dev, allowDevOrigin: false })).toBe(false);
    expect(isTrustedFrameUrl("http://localhost:5173/", { ...dev, devUrl: undefined })).toBe(false);
  });
});

// ── evaluateSender ───────────────────────────────────────────────────────────

const wc = (destroyed = false) => ({ isDestroyed: () => destroyed });
const frame = (url = fileUrl("index.html"), parent: unknown = null) => ({ url, parent });
const deps: SenderDeps = {
  roleOf,
  isTrustedUrl: (u) => isTrustedFrameUrl(u, packaged),
};
const mk = (role: WindowRole | null, over: Record<string, unknown> = {}) => {
  const sender = wc();
  if (role) registerWindowRole(sender, role);
  return { sender, senderFrame: frame(), ...over };
};

describe("evaluateSender", () => {
  it("accepts the expected window, top-level frame, trusted origin", () => {
    expect(evaluateSender(mk("main"), ["main"], deps)).toEqual({ ok: true, role: "main" });
  });
  it("accepts a meeting window on a channel that allows main-or-meeting", () => {
    expect(evaluateSender(mk("meeting"), allowedRoles("rtc:send"), deps).ok).toBe(true);
  });
  it("rejects the WRONG window kind (sticky calling a main-only channel)", () => {
    expect(evaluateSender(mk("sticky"), allowedRoles("auth:refresh-token"), deps)).toEqual({
      ok: false,
      reason: "role-not-allowed",
      role: "sticky",
    });
  });
  it("rejects a meeting window on a main-only channel (it loads the same preload but must not reach secrets)", () => {
    expect(evaluateSender(mk("meeting"), allowedRoles("auth:token"), deps).ok).toBe(false);
  });
  it("rejects a webContents that was never registered with a role", () => {
    expect(evaluateSender(mk(null), ["main"], deps)).toMatchObject({ ok: false, reason: "unknown-window" });
  });
  it("rejects an untrusted origin in the right window", () => {
    const e = mk("main", { senderFrame: frame("https://evil.example/") });
    expect(evaluateSender(e, ["main"], deps)).toMatchObject({ ok: false, reason: "untrusted-origin" });
  });
  it("rejects a subframe even of a trusted page", () => {
    const e = mk("main", { senderFrame: frame(fileUrl("index.html"), { url: fileUrl("index.html") }) });
    expect(evaluateSender(e, ["main"], deps)).toMatchObject({ ok: false, reason: "subframe" });
  });
  it("rejects a destroyed sender", () => {
    const sender = wc(true);
    registerWindowRole(sender, "main");
    expect(evaluateSender({ sender, senderFrame: frame() }, ["main"], deps)).toMatchObject({ ok: false, reason: "destroyed-sender" });
  });
  it("treats a sender whose isDestroyed() throws as destroyed", () => {
    const sender = { isDestroyed: () => { throw new Error("Object has been destroyed"); } };
    registerWindowRole(sender, "main");
    expect(evaluateSender({ sender, senderFrame: frame() }, ["main"], deps)).toMatchObject({ ok: false, reason: "destroyed-sender" });
  });
  it("rejects a null/undefined senderFrame (frame gone or navigated) and never falls back to the current URL", () => {
    expect(evaluateSender(mk("main", { senderFrame: null }), ["main"], deps)).toMatchObject({ ok: false, reason: "no-frame" });
    expect(evaluateSender(mk("main", { senderFrame: undefined }), ["main"], deps)).toMatchObject({ ok: false, reason: "no-frame" });
  });
  it("rejects a frame whose url getter throws (disposed between checks)", () => {
    const senderFrame = { get url(): string { throw new Error("disposed"); }, parent: null };
    expect(evaluateSender(mk("main", { senderFrame }), ["main"], deps)).toMatchObject({ ok: false, reason: "malformed-frame" });
  });
  it.each([
    ["undefined", undefined],
    ["null", null],
    ["a string", "event"],
    ["empty object", {}],
    ["sender without isDestroyed", { sender: {}, senderFrame: frame() }],
    ["sender is a string", { sender: "wc", senderFrame: frame() }],
    ["frame is a string", mk("main", { senderFrame: "frame" })],
    ["frame url is not a string", mk("main", { senderFrame: { url: 5, parent: null } })],
  ])("fails closed on malformed context: %s", (_n, event) => {
    expect(evaluateSender(event, ["main"], deps).ok).toBe(false);
  });
  it("an empty allowed-role list denies everyone (unlisted channel)", () => {
    expect(evaluateSender(mk("main"), allowedRoles("no:such-channel"), deps).ok).toBe(false);
  });
  it("denial verdicts carry only a reason code and role — no URL, payload or token", () => {
    const v = evaluateSender(mk("main", { senderFrame: frame("https://evil.example/?token=secret") }), ["main"], deps);
    expect(JSON.stringify(v)).not.toMatch(/evil|secret|token/);
  });
});

describe("window roles", () => {
  it("isWindowRole accepts exactly the five window labels used by hardenWindow()", () => {
    for (const r of WINDOW_ROLES) expect(isWindowRole(r)).toBe(true);
    expect(["main", "meeting", "meeting-invite", "sticky", "sticky-chat"]).toEqual([...WINDOW_ROLES]);
    expect(isWindowRole("popup")).toBe(false);
    expect(isWindowRole(undefined)).toBe(false);
  });
});

// ── Inventory: every ipcMain channel in source is in the policy table, and the reverse ──

const MAIN_DIR = __dirname;
const sources = readdirSync(MAIN_DIR)
  .filter((f) => f.endsWith(".ts") && !f.endsWith(".test.ts"))
  .map((f) => ({ f, text: readFileSync(join(MAIN_DIR, f), "utf8") }));

/** Channel strings registered via ipcMain.on/handle or trustedOn/trustedHandle (string literal may follow a newline). */
function registeredChannels(): Map<string, string[]> {
  const out = new Map<string, string[]>();
  const re = /\b(?:ipcMain\.(?:on|handle|once)|trustedOn|trustedHandle)\(\s*"([^"]+)"/g;
  for (const { f, text } of sources) {
    for (const m of text.matchAll(re)) out.set(m[1]!, [...(out.get(m[1]!) ?? []), f]);
  }
  return out;
}

describe("IPC inventory", () => {
  const registered = registeredChannels();

  it("every registered channel has a policy entry (otherwise it would be unreachable)", () => {
    const missing = [...registered.keys()].filter((c) => !(c in IPC_CHANNEL_ROLES));
    expect(missing).toEqual([]);
  });

  it("every policy entry corresponds to a registered channel (no stale policy)", () => {
    const stale = Object.keys(IPC_CHANNEL_ROLES).filter((c) => !registered.has(c));
    expect(stale).toEqual([]);
  });

  it("every policy entry lists at least one valid role", () => {
    for (const roles of Object.values(IPC_CHANNEL_ROLES)) {
      expect(roles.length).toBeGreaterThan(0);
      for (const r of roles) expect(isWindowRole(r)).toBe(true);
    }
  });

  it("raw ipcMain registrations remain only where documented (identity-checked exceptions + removable one-shots)", () => {
    // Files whose handlers go through deps.fromMainWindow()/a local main-window identity
    // check. fromMainWindow() in index.ts delegates to the validated check; file-sink and
    // attachment-open keep their own identity check (their tests use fake events) — see
    // ELECTRON_IPC_SENDER_INVENTORY.md "Exceptions".
    const allowedRaw = new Set([
      "ipc-prefs.ts",
      "ipc-incoming-call.ts",
      "ipc-auth.ts",
      "file-sink.ts",
      "attachment-open.ts",
      "index.ts", // app:quit-ready one-shot (calls isTrustedSender itself)
      "meeting-window-manager.ts", // meeting-window:close-ready one-shot (calls isTrustedSender itself)
      "ipc-sender.ts", // the wrapper itself
    ]);
    const offenders = sources
      .filter(({ f, text }) => /\bipcMain\.(on|handle|once)\(/.test(text) && !allowedRaw.has(f))
      .map(({ f }) => f);
    expect(offenders).toEqual([]);
  });

  it("files that keep raw registrations still reference a main-window or trusted-sender check", () => {
    for (const f of ["ipc-prefs.ts", "ipc-incoming-call.ts", "ipc-auth.ts", "file-sink.ts", "attachment-open.ts"]) {
      const text = sources.find((s) => s.f === f)!.text;
      expect(text, f).toMatch(/fromMainWindow/);
    }
    for (const f of ["index.ts", "meeting-window-manager.ts"]) {
      expect(sources.find((s) => s.f === f)!.text, f).toMatch(/isTrustedSender\(/);
    }
  });

  it("hardenWebContents registers the window role (so no window can exist without one)", () => {
    expect(sources.find((s) => s.f === "harden.ts")!.text).toMatch(/registerWindowRole\(wc, label\)/);
  });

  it("every BrowserWindow factory passes a label that is a window role", () => {
    const labels: string[] = [];
    for (const { text } of sources) for (const m of text.matchAll(/hardenWindow\([^,]+,\s*"([^"]+)"\)/g)) labels.push(m[1]!);
    expect(labels.sort()).toEqual([...WINDOW_ROLES].sort());
  });
});
