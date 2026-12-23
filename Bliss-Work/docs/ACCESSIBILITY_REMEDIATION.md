# Accessibility remediation (Microsoft Store pre-certification, 2026-12-23)

Scope: BlissWork's own UI (shared `packages/ui`, `packages/app`, `apps/web`, `apps/desktop` renderer), responding to the static
review in `BlissWork-MS-Store-Audit-2026-12-23/evidence/a11y_windows.md` (defects D1-D20, called A-01..A-20 here).

**WCAG 2.2 AA conformance is NOT claimed.** The audit was static, and so is this remediation: everything below was verified
with unit tests (vitest + jsdom), source-scan guard tests, a contrast calculation, and `tsc`. **No screen reader (Narrator,
NVDA, JAWS), no Windows High Contrast / contrast themes, no real browser or Electron rendering, and no zoom/reflow testing
were available.** Items are therefore marked FIXED-UNIT-TESTED (a test proves the code does what is intended), never "PASS".
The manual plan at the end must be executed on Windows before any conformance statement is made.

## Defect table

| ID | Audit finding | Root cause | Change | Test(s) | Status |
|---|---|---|---|---|---|
| A-01 | Image-only CAPTCHA with no non-visual alternative (3.3.8 / 1.1.1) | Login / Onboarding CAPTCHA | **Not changed, by organisational decision:** the existing image CAPTCHA is the only CAPTCHA method. No alternative challenge, bypass or exemption was added (a proof-of-work alternative that was drafted during this remediation was removed again). | n/a | NOT FIXED (owner decision). The image field keeps its label and case hint; people who cannot use it need another route, which is not provided. |
| A-02 | Focus ring is `outline-none` + `ring-*` (box-shadow); vanishes in forced-colors (2.4.7/1.4.11) | Tailwind v4 `outline-none` = `outline-style:none`; box-shadow is dropped by Windows contrast themes | New `@media (forced-colors: active)` block in `theme.css` (unlayered, so it beats the utility layer) with `:focus-visible{outline:2px solid Highlight}`, gradient buttons/links/glass/mesh surfaces flattened to system colours with a `ButtonBorder` border, selected/pressed/current states -> `Highlight`/`HighlightText`, disabled -> `GrayText`, data-mark SVGs/charts `forced-color-adjust:none`. No per-component class change was needed for this. | `theme/accessibilityCss.test.ts` (forced-colors block present), `a11y/a11ySourceGuards.test.ts` (an `outline-none` class string must supply its own ring/border), `a11y/primitives.a11y.test.tsx` | FIXED-UNIT-TESTED. Rendering in real High Contrast NOT verified |
| A-03 | 12 `role="menu"` popups with no arrow-key navigation | No roving focus | New `lib/useMenuKeyboard.ts` (focus first item on open, roving tabindex, Up/Down wrap, Home/End, Escape closes + returns focus to opener, Tab closes) wired into Rail "More", ChannelsList, ChatsList, SettingsTheme, GetApp, MeetingFilterMenu, MeetingRow, ConversationMenu, ProfileMenu, MessageActions, CallMenu, LanguageSwitcher; org switcher is a `role="dialog"` with `aria-haspopup="dialog"`; triggers carry `aria-haspopup`/`aria-expanded` | `lib/useMenuKeyboard.test.tsx` (10, incl. the real `CallMenu`) | FIXED-UNIT-TESTED (menus other than CallMenu rely on the shared hook, not individually exercised) |
| A-04 | Clickable `<tr>` and click-only Lightbox zoom | Pointer-only handlers | OrgActivity member name and admin PeopleSections workspace name are real `<button>`s (`aria-expanded` for the latter); Lightbox zoom is an `aria-pressed` toggle button | `Lightbox.a11y.test.tsx`; guard `clickableWithoutKeyboard` | FIXED-UNIT-TESTED (row buttons: guard test only, no behaviour test) |
| A-05 | Text contrast (success 2.50, warning 1.90, danger 4.04, placeholder 2.74, muted on surface-2 4.40, accent text 2.43-4.47, white-on-fill 2.09-4.04) | Tokens chosen as fills, reused as text | Darkened light `--color-success/danger/warning`, dark danger lightened, muted darkened (all themes); new `--color-accent-ink` (accent as text/ring, per theme and per mode), new `--color-success-fg`/`--color-danger-fg` for labels on filled buttons/badges; ~196 files migrated (`text-accent` -> `text-accent-ink`, `text-white` on status fills -> `*-fg`, placeholder opacity removed) | `themeContrast.test.ts` (computes ratios for every shipped theme x light/dark, 12 combinations) + guard tests | FIXED-UNIT-TESTED for the measured pairs (table below). Text on gradients, photos and ad-hoc `text-white` fills not covered; text <= 11px unchanged |
| A-06 | Control boundaries 1.2-1.3:1; focus ring 1.4-2.5:1 | Hairline `--color-border` for inputs; `ring-accent/40` | New `--color-border-strong` (>= 3:1) on all text inputs/textareas/selects (47 tags / 31 files) and secondary buttons; focus rings use `accent-ink` at full strength | `themeContrast.test.ts` | FIXED-UNIT-TESTED for form fields/rings. Card, divider and non-secondary-button borders remain decorative hairlines (not "required to identify a control") |
| A-07 | ~45 placeholder-only controls | No programmatic name | `aria-label` added to ~35 controls (search/name/password/code/composer/comment/schedule/recurrence fields); strings in new `a11y` i18n namespace | `a11ySourceGuards.test.ts` `controlWithoutName` (every production input/select/textarea needs a name or is allow-listed with reason) | FIXED-UNIT-TESTED. ExtMail wrapper-label components assumed to render `<label>`; not verified |
| A-08 | Chat lists have no live region | None | New `features/IncomingMessageAnnouncer.tsx` (sr-only `role="log" aria-live="polite" aria-relevant="additions"`): announces only newly appended incoming messages; not history, own, pending, deleted, system, prepended pages, or an initial load; keeps last 3 | `IncomingMessageAnnouncer.test.tsx` (9) | FIXED-UNIT-TESTED. Not heard through a screen reader. The first message into an empty conversation is not announced (indistinguishable from initial load) |
| A-09 | Dialogs without focus management | Ad-hoc handlers | Lightbox, DocumentViewer, Exemptions revoke dialog now use the shared `useDialogBehavior` (Escape, Tab trap, initial focus, restore); exemptions dialog also localised + `role="alert"` errors. Call/meeting notices (`IncomingMeetingNotice`, `ScheduledMeetingNotice`, `RejoinPrompt`, `UpdateGate`) get `useNoticeFocus` (focus the primary action only when nothing has focus; `always` for UpdateGate) plus sr-only `alert`/`status` announcements | `Lightbox.a11y.test.tsx` (6), `noticeFocus.a11y.test.tsx` (4); existing Lightbox/DocumentViewer/notice tests still green | FIXED-UNIT-TESTED for Lightbox and notices. DocumentViewer and Exemptions dialog share the hook but have no new dialog-specific test. **Deliberate design decision:** notices are NOT focus-trapped or modal, so an incoming call cannot swallow keystrokes typed into the composer or the call controls; a keyboard user who is mid-task reaches them by Tab |
| A-10 | Login lacks `autoComplete`/`name` | - | Already present from other workers on Login/Onboarding/Invite; added `one-time-code` on step-up code fields, `new-password` on PasswordField | guard test + existing tests | FIXED-UNIT-TESTED |
| A-11 | framer-motion/animate-* ignore reduced motion | No `MotionConfig` | New `lib/ReducedMotionProvider.tsx` (`MotionConfig reducedMotion="user"`) wrapping the app in `App.tsx`; `theme.css` `prefers-reduced-motion` rule stops `animate-pulse/ping/bounce` | `ReducedMotionProvider.test.tsx`, `accessibilityCss.test.ts` | FIXED-UNIT-TESTED (the OS preference was not toggled) |
| A-12 | Targets < 24px | - | AddParticipantsPicker remove, TaskParticipants, BrowserStickies nav -> 24px | none (class change) | PARTIAL: desktop `sticky.tsx` prev/next (`w-4`) left because the frameless sticky window has a fixed width budget (comment in file); needs design decision |
| A-13 | Sticky notes move by pointer only | - | **Reverted 2026-12-23 (necessity audit):** the Alt+Shift+Arrow nudge in `BrowserStickies` had no test, so it was removed rather than shipped unverified. | none | NOT FIXED: keyboard alternative to dragging still missing; re-add with a test. |
| A-14 | No skip link; unnamed `nav`s; nested `main` | - | New `SkipToMain` (button, since the desktop uses HashRouter), `<main id="main" tabIndex=-1>`, both Rail `<nav aria-label>`, Analytics `<main>` -> `<div>`; bell name includes the unread count (A-20) | `SkipToMain.test.tsx`, `Rail.a11y.test.tsx`, `TopNavbar.a11y.test.tsx` | FIXED-UNIT-TESTED (skip link target is `main` only in AppShell) |
| A-15 | Tables: no scope/caption | - | `scope="col"` on header cells (OrgActivity, admin `ui.tsx`, FeatureControlSection, WorkspaceWorkloadTable, SheetGrid); captions on OrgActivity and WorkspaceWorkloadTable | guard test (th scope) | PARTIAL: admin-console tables have `scope` but no caption, and the admin console strings are hard-coded English (pre-existing) |
| A-16 | Fixed-height shell, 200%/400% zoom, 320px reflow | Layout | NOT changed | none | NOT FIXED: needs manual test; may require layout work |
| A-17 | Login errors only in toasts | - | Inline `role="alert"` error (`#login-error`), `aria-invalid`, `aria-describedby` on both fields; toast kept for the other branches | `Login.inlineError.a11y.test.tsx`, `Login*.test.tsx` | FIXED-UNIT-TESTED (login only; other forms keep their existing errors) |
| A-18 | Charts: colour + legend only | - | BarChart gets an sr-only list of every column; Heatmap cells contain their value as text; marks `forced-color-adjust:none` | `a11y/primitives.a11y.test.tsx` | PARTIAL: Donut/Flow/Pulse SVG charts keep only a generic `aria-label`; Heatmap legend "Less/More" still English |
| A-19 | Consistent help / redundant entry (3.2.6/3.3.7) | Not assessable statically | NOT changed | none | NOT FIXED / not assessed |
| A-20 | Bell named by title only; 9 inputs with `outline-none` and no replacement | - | Bell name includes the count, badge `aria-hidden`; the 9 inputs get a visible border + ring (or wrapper `focus-within` ring); guard test forbids the pattern | `TopNavbar.a11y.test.tsx`, `a11ySourceGuards.test.ts` | FIXED-UNIT-TESTED |

## Contrast (computed, not measured on screen)

Ratios from `theme.css` tokens, 6 theme families x light/dark (12 combinations), range across all 12; the 'before' tokens are
the committed `HEAD` `theme.css` (reproduced by a test as 2.50 / 1.90 / 4.04 on the original success/warning/danger).
Threshold: 4.5:1 for text, 3:1 for control boundaries and focus rings.

| Pair | Before | After |
|---|---|---|
| Muted text on surface | 4.76 - 7.20 | 5.20 - 7.20 |
| Muted text on surface-2 | 4.33 - 6.93 | 4.73 - 6.93 |
| Placeholder on surface | 2.72 - 4.12 | 5.20 - 7.20 |
| Accent as text on surface | 2.43 (teal) - 8.66 | 5.08 - 8.66 |
| Accent as text on accent-soft | 2.33 - 7.40 | 4.60 - 7.40 |
| Focus ring on surface | 1.66 - 3.54 | 5.08 - 8.66 |
| Success text on surface | 2.50 - 8.83 | 5.93 - 8.83 |
| Warning text on surface | 1.90 - 10.41 | 6.21 - 10.41 |
| Danger text on surface | 4.04 - 5.84 | 5.87 - 6.42 |
| Label on danger fill | 3.16 - 4.04 | 6.26 - 7.31 |
| Label on success fill | 2.09 - 2.50 | 5.93 - 10.05 |
| Form-field border on surface | 1.20 - 1.85 | 3.65 - 4.02 |

Further per-pair assertions (badge tints, bubble background for muted text, border-strong and ink on every ground) live in
`packages/ui/src/theme/themeContrast.test.ts`. Custom themes: the user's accent is used unchanged as the ink and as the fill, so
a custom accent can still fail contrast (the user's choice); neutrals follow the preset values.

Visible change: the light theme's success/danger/warning, muted greys and form borders are somewhat darker, and Teal/Lime accent
text and focus rings use a deeper shade than the accent fill. The gradient brand look is unchanged.

## Regression guards (new)

`packages/app/src/a11y/a11ySourceGuards.test.ts` scans every production `.tsx` under `packages/app`, `packages/ui`, `apps/web`
and the desktop renderer (298 files at the time of writing) for: `outline-none` without a ring; dimmed
placeholders; bare `text-accent`; white text on status fills; raw status text colours; images without `alt`; icon-only buttons
without a name; click handlers on non-interactive elements without keyboard support; form controls without a name. Every
exception is allow-listed in the test with a reason, and each rule has a negative-control test. This is a heuristic scan, not a
substitute for axe (not installed; no dependency was added).

## What remains (not done)

- Everything in the manual plan below, including whether a Narrator/NVDA user can actually operate chat, menus and dialogs.
- A-12 desktop sticky prev/next, A-13 MiniMeeting drag, A-15 admin captions, A-16 reflow/zoom, A-18 non-bar charts, A-19.
- Admin-console strings hard-coded in English; Heatmap legend "Less/More" hard-coded.
- New translations (`a11y.json` x 8 locales, German/Spanish/French/Portuguese/Japanese/Korean/Chinese/Hindi) were written by the
  developer/AI, not native speakers: **needs native review**.
- Text on gradients/photos, remaining `text-white` on non-status fills, `bg-amber-500` literals and <= 11px text were not audited.
- An automated engine (axe-core / eslint-plugin-jsx-a11y) is recommended in CI; it requires adding a dependency (owner decision).

## Manual test plan (Windows; required before any conformance claim)

Run on the Store-packaged build (MSIX) and, for the web build, in Edge. Record pass/fail per step with a screenshot or recording.

1. **Narrator** (Win+Ctrl+Enter), then repeat steps 1-8 with **NVDA** + Edge/Electron:
   1. Sign in (email, password, CAPTCHA alternative, MFA): every field is announced by name; the error text is read when
      sign-in fails; autofill works.
   2. Press Tab once on the app shell: "Skip to main content" appears, Enter moves focus to the main region.
   3. Landmarks list (Narrator Caps+F5 / NVDA D): navigation regions are named, and there is exactly one main (no nested main).
   4. Open each menu (More, channels, chats, theme, Get app, meeting filter/row, conversation, profile, message actions, call,
      language): arrow keys move, Home/End work, Escape returns focus to the button, items are announced "menu item".
   5. In a chat: have a second account send messages; the new message is read once, with the sender; history is not read on
      opening a conversation; own messages are not read.
   6. Open Lightbox and the document viewer: focus moves in, Tab never leaves, Escape closes and focus returns; zoom toggle
      announces pressed/not pressed. Open the exemption revoke dialog and submit empty: the error is read.
   7. Receive a call and a "meeting starting" notice while idle (focus lands on Accept/Join) and while typing a message
      (focus must stay in the composer; the notice is still announced).
   8. Notification bell: announced with the unread count. Tables (workload, activity, admin): row/column headers read.
2. **High Contrast**: Settings > Accessibility > Contrast themes, test Aquatic, Desert, Dusk, Night sky, and Alt+Left Shift+PrtScn
   toggling while the app is running. For each: every focusable control shows a visible focus indicator; text fields have a
   visible boundary; gradient buttons, glass panels, the auth hero and badges are legible; selected tab/toggle/current item is
   distinguishable; disabled controls are distinguishable; chart marks and heatmap cells retain their colours and are not
   replaced by a single colour; icons remain visible.
3. **Zoom/reflow**: browser zoom 200% and 400% on 1280px wide (equivalent 320 CSS px), Windows text scaling 125% to 225% in the
   Electron app. Nothing is clipped, no horizontal scrolling of the shell, no overlapping controls (A-16 is NOT fixed; expect
   findings).
4. **Keyboard only**: complete sign-in, send a message, create a task, create a meeting, move a sticky note with Alt+Shift+Arrow,
   without a mouse; no keyboard trap; focus always visible.
5. **Reduced motion**: Settings > Accessibility > Visual effects > Animation effects OFF; the app's page/panel transitions and
   pulsing/pinging indicators should stop moving.
6. **Touch/pen** target sizes on a touch device (A-12 is partial).
7. **Voice Access** ("click <name>"): controls that were title-only now have names; verify the common ones.

Any failure must be logged as a defect; do not mark the app WCAG 2.2 AA conformant until this plan has been executed and passed.
