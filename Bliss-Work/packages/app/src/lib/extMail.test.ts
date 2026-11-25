import { describe, expect, it } from "vitest";
import type { ExtMessageDTO } from "@taskboard/shared";
import {
  addressesExcept,
  buildSandboxDoc,
  extForwardPrefill,
  extReplyPrefill,
  resolveCids,
  serverFolder,
} from "./extMail";
import { listModeFor } from "./extMailPrefs";

const msg = (over: Partial<ExtMessageDTO> = {}): ExtMessageDTO => ({
  id: "11111111-1111-4111-8111-111111111111",
  source: "EXTERNAL",
  accountId: "22222222-2222-4222-8222-222222222222",
  accountEmail: "me@example.com",
  folder: "inbox",
  from: { name: "Bob", address: "bob@example.org" },
  to: [{ name: "", address: "me@example.com" }, { name: "", address: "carol@example.net" }],
  cc: [{ name: "", address: "dan@example.net" }],
  subject: "Quarterly numbers",
  snippet: "",
  receivedAt: "2026-01-02T15:04:05Z",
  isRead: false,
  isStarred: false,
  isAnswered: false,
  hasAttachments: false,
  bodyText: "line one\nline two",
  bodyHtml: "",
  bodyState: "full",
  attachments: [],
  ...over,
});

describe("buildSandboxDoc", () => {
  const doc = buildSandboxDoc("<p>hello</p>");
  it("wraps the html in a document with a locked-down CSP", () => {
    expect(doc).toContain("<p>hello</p>");
    expect(doc).toMatch(/Content-Security-Policy/);
    expect(doc).toContain("default-src 'none'");
    // Nothing can be fetched from the network, nothing can be submitted.
    expect(doc).toContain("img-src blob: data:");
    expect(doc).not.toMatch(/img-src[^;]*https?:/);
    expect(doc).toContain("form-action 'none'");
    expect(doc).toContain("base-uri 'none'");
    expect(doc).toContain('name="referrer" content="no-referrer"');
  });
  it("adds no script of its own", () => {
    expect(doc.toLowerCase()).not.toContain("<script");
  });
});

describe("resolveCids", () => {
  it("swaps cid: references for this message's own object URLs, and only those", () => {
    const out = resolveCids('<img src="cid:logo@x"><img src="cid:other">', new Map([["logo@x", "blob:abc"]]));
    expect(out).toBe('<img src="blob:abc"><img src="cid:other">');
  });
});

describe("addressesExcept", () => {
  it("drops the reader and duplicates, case-insensitively, and blanks", () => {
    expect(addressesExcept([{ address: "Me@Example.com" }, { address: "a@b.com" }, { address: "A@B.com" }, { address: "" }], "me@example.com")).toEqual(["a@b.com"]);
  });
});

describe("reply and forward", () => {
  it("Reply goes to the sender; Reply all adds everyone else but the reader", () => {
    const one = extReplyPrefill(msg(), false, "me@example.com");
    expect(one.to).toEqual(["bob@example.org"]);
    expect(one.cc).toEqual([]);
    expect(one.subject).toBe("Re: Quarterly numbers");
    expect(one.replyToMessageId).toBe(msg().id);
    expect(one.accountId).toBe(msg().accountId);
    const all = extReplyPrefill(msg(), true, "me@example.com");
    expect(all.to).toEqual(["bob@example.org"]);
    expect(all.cc).toEqual(["carol@example.net", "dan@example.net"]);
  });
  it("never stacks Re: / Fwd: prefixes", () => {
    expect(extReplyPrefill(msg({ subject: "Re: hi" }), false, "me@example.com").subject).toBe("Re: hi");
    expect(extReplyPrefill(msg({ subject: "RE: hi" }), false, "me@example.com").subject).toBe("RE: hi");
    expect(extForwardPrefill(msg({ subject: "Fwd: hi" })).subject).toBe("Fwd: hi");
    expect(extForwardPrefill(msg()).subject).toBe("Fwd: Quarterly numbers");
  });
  it("replying to your own Sent copy writes to the original recipients, not to yourself", () => {
    const sent = msg({ folder: "sent", from: { name: "Me", address: "me@example.com" }, to: [{ name: "", address: "bob@example.org" }] });
    expect(extReplyPrefill(sent, false, "me@example.com").to).toEqual(["bob@example.org"]);
  });
  it("quotes the original and a forward carries its text", () => {
    expect(extReplyPrefill(msg(), false, "me@example.com").quoted).toContain("> line one\n> line two");
    const f = extForwardPrefill(msg());
    expect(f.to).toEqual([]);
    expect(f.quoted).toContain("Forwarded message");
    expect(f.quoted).toContain("line two");
    // A forward is a NEW message, not a reply: it must not claim to answer anything.
    expect(f.replyToMessageId).toBeUndefined();
  });
});

describe("folder mapping and list mode", () => {
  it("maps the UI's folders onto the server's", () => {
    expect(serverFolder("deleted")).toBe("trash");
    expect(serverFolder("favorites")).toBe("inbox");
    expect(serverFolder("archive")).toBe("archive");
    expect(serverFolder("sent")).toBe("sent");
  });
  it("keeps the untouched internal list unless external mail is on AND not filtered to Internal", () => {
    expect(listModeFor(false, "all")).toBe("internal");
    expect(listModeFor(false, "external")).toBe("internal");
    expect(listModeFor(true, "internal")).toBe("internal");
    expect(listModeFor(true, "all")).toBe("unified");
    expect(listModeFor(true, "external")).toBe("unified");
  });
});
