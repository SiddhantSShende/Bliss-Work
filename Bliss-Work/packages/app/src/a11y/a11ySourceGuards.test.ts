/**
 * Mechanical accessibility guards over the production source (audit findings A-02, A-04, A-05, A-07, A-20).
 * Each rule has a short rationale and, where the heuristic cannot decide, an ALLOWLIST ENTRY WITH A REASON.
 * Adding a violation fails here; adding an allowlist entry is a reviewed decision. The rules themselves
 * (a11yRules.ts) are proven to fire by the negative-control tests at the bottom.
 *
 * These are static heuristics (see sourceScan.ts). They prove the absence of specific patterns, not that the UI is
 * accessible — see docs/ACCESSIBILITY_REMEDIATION.md for what still needs a screen reader and Windows High Contrast.
 */
import { describe, expect, it } from "vitest";
import {
  bareAccentText,
  clickableWithoutKeyboard,
  controlWithoutName,
  dimmedPlaceholder,
  iconOnlyWithoutName,
  imgWithoutAlt,
  outlineNoneWithoutRing,
  
  rawStatusTextColour,
  whiteTextOnStatusFill,
} from "./a11yRules";
import { productionTsx, type SourceFile } from "./sourceScan";

const FILES: SourceFile[] = productionTsx();

/** "path:line" of every violation not covered by an allowlist entry (a whole path, or path:line). */
function scan(rule: (text: string) => number[], allow: Record<string, string> = {}): string[] {
  const out: string[] = [];
  for (const f of FILES) {
    if (f.path in allow) continue;
    for (const line of rule(f.text)) if (!(`${f.path}:${line}` in allow)) out.push(`${f.path}:${line}`);
  }
  return out;
}

describe("sanity: the scanner sees the app", () => {
  it("finds the production sources it is supposed to guard", () => {
    expect(FILES.length).toBeGreaterThan(250);
    expect(FILES.some((f) => f.path === "packages/ui/src/components/Button.tsx")).toBe(true);
    expect(FILES.some((f) => f.path.endsWith("routes/Login.tsx"))).toBe(true);
  });
});

describe("A-02 focus visibility (Windows High Contrast)", () => {
  // outline-none removes the browser's focus indicator in NORMAL mode, so the same class string must supply its
  // own (a ring, a border change, or a focus-within on the wrapper). Forced-colours mode is covered globally by
  // the `:focus-visible` rule in packages/ui/src/theme.css (see accessibilityCss.test.ts).
  const ALLOW_NO_RING: Record<string, string> = {
    "packages/app/src/features/MailAddressField.tsx":
      "bare input inside a wrapper div that carries focus-within:ring-2 (the visible field)",
    "packages/app/src/features/CallRoster.tsx": "bare input inside a <label> that carries focus-within:ring-1",
    "packages/app/src/features/OrgSwitcher.tsx": "bare input inside a <label> that carries focus-within:ring-2",
  };
  it("every class string that removes the default outline also supplies a focus ring/border", () => {
    expect(scan(outlineNoneWithoutRing, ALLOW_NO_RING)).toEqual([]);
  });
});

describe("A-05/A-06 colour tokens at the call sites", () => {
  it("placeholders are not dimmed with an opacity modifier (placeholder:text-muted/70 was 2.7:1)", () => {
    expect(scan(dimmedPlaceholder)).toEqual([]);
  });
  it("accent as TEXT uses text-accent-ink (text-accent is a fill colour: 4.47:1 on white in the default theme, 2.4:1 in Teal)", () => {
    expect(scan(bareAccentText)).toEqual([]);
  });
  it("text on a danger/success fill uses text-danger-fg / text-success-fg, never text-white", () => {
    expect(scan(whiteTextOnStatusFill)).toEqual([]);
  });
  it("no raw red/emerald/amber-500 text colours (they miss 4.5:1 on white); use the danger/success/warning tokens", () => {
    expect(scan(rawStatusTextColour)).toEqual([]);
  });
});

describe("A-04 / A-07 mechanical element rules", () => {
  it("every <img> has an alt attribute", () => {
    expect(scan(imgWithoutAlt)).toEqual([]);
  });

  it("an icon-only <button>/<IconButton> has an accessible name (aria-label, aria-labelledby or title)", () => {
    expect(
      scan(iconOnlyWithoutName, {
        "packages/app/src/routes/ForgotPassword.tsx:54":
          "a <button> passed as a <Trans components> slot: its text is the translated markup around it",
      }),
    ).toEqual([]);
  });

  // Elements that are not interactive by default must not carry a click handler unless they are given a role and a
  // keyboard path. The exceptions are click-shields (stopPropagation), backdrops, and rows whose cell holds the real control.
  it("a div/span/li/td/tr with onClick has role+tabIndex, or is a click-shield/backdrop", () => {
    expect(
      scan(clickableWithoutKeyboard, {
        "packages/app/src/features/Lightbox.tsx:148":
          "image click-to-zoom is a mouse shortcut; the keyboard/AT path is the aria-pressed zoom button in the toolbar (Lightbox.a11y.test)",
        "packages/app/src/features/MailAddressField.tsx:94": "wrapper click only forwards focus to the input inside it; the input is the control",
        "packages/app/src/features/MeetingDialogShell.tsx:43":
          "backdrop click-to-dismiss; Escape and the dialog's own close button come from useDialogBehavior",
        "packages/app/src/features/admin/PeopleSections.tsx:265": "row click is a mouse shortcut; the name cell is a real aria-expanded <button>",
        "packages/app/src/routes/OrgActivity.tsx:153": "row click is a mouse shortcut; the member name cell is a real <button> (OrgActivity.a11y.test)",
      }),
    ).toEqual([]);
  });

  it("every input/textarea/select has an accessible name (a placeholder is not one)", () => {
    expect(
      scan(controlWithoutName, {
        "packages/app/src/features/CallChat.tsx:30": "inside a doc comment (`<select>` in prose); the real control has aria-label",
      }),
    ).toEqual([]);
  });
});

/** Negative controls: each rule must FIRE on the pattern it exists for, or a green run above proves nothing. */
describe("the rules detect what they claim to", () => {
  it("outline-none without a ring", () => {
    expect(outlineNoneWithoutRing('<input className="rounded outline-none" />')).toEqual([1]);
    expect(outlineNoneWithoutRing('<input className="rounded outline-none focus-visible:ring-2" />')).toEqual([]);
    expect(outlineNoneWithoutRing('<input className="outline-none focus-visible:border-accent-ink" />')).toEqual([]);
  });
  it("dimmed placeholders", () => expect(dimmedPlaceholder('<i className="placeholder:text-muted/70" />')).toEqual([1]));
  it("bare text-accent but not text-accent-ink / text-accent-fg", () => {
    expect(bareAccentText('<i className="hover:text-accent" />')).toEqual([1]);
    expect(bareAccentText('<i className="text-accent-ink text-accent-fg" />')).toEqual([]);
  });
  it("white text on a danger fill", () => {
    expect(whiteTextOnStatusFill('<b className="bg-danger px-2 text-white" />')).toEqual([1]);
    expect(whiteTextOnStatusFill('<b className="bg-danger/10 text-white" />')).toEqual([]);
    expect(whiteTextOnStatusFill('<b className="bg-danger text-danger-fg" />')).toEqual([]);
  });
  it("raw status colours", () => expect(rawStatusTextColour('<p className="text-red-500" />')).toEqual([1]));
  it("an <img> without alt", () => {
    expect(imgWithoutAlt('<img src="x" />')).toEqual([1]);
    expect(imgWithoutAlt('<img src="x" alt="" />')).toEqual([]);
  });
  it("an icon-only button", () => {
    expect(iconOnlyWithoutName("<button onClick={go}><X size={14} /></button>")).toEqual([1]);
    expect(iconOnlyWithoutName('<button onClick={go} aria-label="Close"><X size={14} /></button>')).toEqual([]);
    expect(iconOnlyWithoutName('<button onClick={go} title="Close"><X /></button>')).toEqual([]);
    expect(iconOnlyWithoutName("<button onClick={go}><X /> Close</button>")).toEqual([]);
    expect(iconOnlyWithoutName("<IconButton onClick={go}><Bell /></IconButton>")).toEqual([1]);
  });
  it("a clickable div", () => {
    expect(clickableWithoutKeyboard("<div onClick={() => open()}>x</div>")).toEqual([1]);
    expect(clickableWithoutKeyboard('<tr onClick={() => go()} className="a">x</tr>')).toEqual([1]);
    expect(clickableWithoutKeyboard('<div role="button" tabIndex={0} onClick={open}>x</div>')).toEqual([]);
    expect(clickableWithoutKeyboard("<div onClick={(e) => e.stopPropagation()}>x</div>")).toEqual([]);
  });
  it("an unlabelled control", () => {
    expect(controlWithoutName('<input placeholder="Search" value={q} />')).toEqual([1]);
    expect(controlWithoutName('<Textarea placeholder="Say" />')).toEqual([1]);
    expect(controlWithoutName('<input aria-label="Search" placeholder="Search" />')).toEqual([]);
    expect(controlWithoutName('<label>Name <input value={n} /></label>')).toEqual([]);
    expect(controlWithoutName('<Field label="Name"><Input value={n} /></Field>')).toEqual([]);
  });
});
