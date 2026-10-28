import type { BrowserWindow } from "electron";
import { decideInviteAction } from "./meeting-invite-decision";
import type { MeetingInvite } from "./meeting-invite-decision";
import { createMeetingInviteWindow } from "./meeting-invite-window";

export { decideInviteAction } from "./meeting-invite-decision";
export type { MeetingInvite, InviteBookkeeping, InviteAction } from "./meeting-invite-decision";

/** Mirrors IncomingMeetingNotice's own AUTO_DISMISS_MS (features/
 *  IncomingMeetingNotice.tsx) so desktop and web behave identically: an
 *  invite nobody answers stops interrupting after the same window either
 *  way. Used for a plain FYI with no ring behind it (see `ringing` below). */
const AUTO_DISMISS_MS = 12_000;

/** Mirrors IncomingMeetingNotice's own ADHOC_RING_BACKSTOP_MS — a genuine
 *  ring (ad-hoc, or a MEETING/CHANNEL invite once its own call.ring has
 *  fired) is normally resolved by the server well before this, via the
 *  "meeting-invite:dismiss" IPC main/index.ts sends on call.declined/
 *  no_answer/missed/ended. This is only the backstop for a dropped event. */
const RINGING_BACKSTOP_MS = 35_000;

/**
 * The always-on-top meeting-invite popup — the desktop-level counterpart of
 * IncomingMeetingNotice (packages/app/src/features/IncomingMeetingNotice.tsx),
 * for when BlissWork's own window is not what the user is looking at.
 *
 * ── Real always-on-top, unlike sticky notes ─────────────────────────────────
 * Sticky notes (./sticky-window.ts's createStickyWindow) are deliberately
 * NEVER alwaysOnTop and are OWNED by the main window, specifically so they
 * can never rise above another application — a new task can wait. A meeting
 * invite is the opposite kind of interruption, the same class as an
 * incoming phone call, so its window (./meeting-invite-window.ts) is built
 * the other way: a real OS-level alwaysOnTop window, shown regardless of
 * whether BlissWork's own window is focused, visible, or even open at all —
 * the ws-process that feeds it (see main/index.ts) keeps running in the tray
 * the whole time the app is running, main window or not.
 *
 * ── One popup per meeting, ever ──────────────────────────────────────────────
 * `announced` never shrinks for the life of the process: once a callId has
 * been shown, it is never shown again, no matter how many more
 * call.started/call.waiting/call.ring events arrive for it. That is the
 * desktop half of "exactly one popup per invite" — see
 * IncomingMeetingNotice.tsx's own `seenRef` for the identical rule on web,
 * and its own doc comment for why "while currently showing" alone is not
 * enough (a later event for an already-dismissed call must not bring the
 * popup back).
 *
 * A SECOND, different invite arriving while one is already on screen
 * replaces it (closes the old window, opens a new one) rather than
 * stacking — matching IncomingMeetingNotice's single-slot behaviour on web.
 */
export class MeetingInviteManager {
  private win: BrowserWindow | null = null;
  private current: string | null = null;
  private announced = new Set<string>();
  private dismissTimer: NodeJS.Timeout | null = null;
  /** The invite last shown for `current`, kept so onRendererReady() can
   *  re-push it — see that method's own doc comment. */
  private latestInvite: MeetingInvite | null = null;

  /**
   * A meeting invite arrived (or its details were refreshed — see
   * IncomingMeetingNotice's two-phase call: title immediately, organizer once
   * resolved). Opens the popup for a genuinely new callId; for the SAME
   * callId already on screen, just pushes the fresh title/organizer to the
   * existing window instead of reopening it. Silently does nothing for a
   * callId already shown (and possibly since dismissed) — see the class doc.
   */
  show(invite: MeetingInvite): void {
    const windowAlive = this.win !== null && !this.win.isDestroyed();
    const action = decideInviteAction(
      { current: windowAlive ? this.current : null, announced: this.announced },
      invite.callId,
    );
    if (action === "ignore") return;
    if (action === "update") {
      this.latestInvite = invite;
      this.win!.webContents.send("meeting-invite:update", invite);
      // A MEETING/CHANNEL invite's own call.ring landing just behind its
      // call.started FYI upgrades `ringing` in place — re-arm the backstop
      // at the longer ring duration rather than letting the short FYI timer
      // it opened with still fire early.
      if (invite.ringing && this.dismissTimer) {
        clearTimeout(this.dismissTimer);
        this.dismissTimer = setTimeout(() => this.dismiss(invite.callId), RINGING_BACKSTOP_MS);
      }
      return;
    }
    this.announced.add(invite.callId);
    this.open(invite);
  }

  /** The invite's own Video/Voice/Leave was acted on, or its auto-dismiss
   *  timer fired — either way there is nothing left to show for this call.
   *  A no-op if `callId` is not the one currently open (a stale timer from an
   *  invite already replaced by a newer one). */
  dismiss(callId: string): void {
    if (this.current !== callId) return;
    this.closeCurrent();
  }

  /**
   * The popup's own renderer (renderer/meeting-invite.tsx) has registered its
   * "meeting-invite:update" listener and is ready. Re-push the latest invite
   * so an update sent BEFORE that listener existed — the organizer resolving
   * between IncomingMeetingNotice's two show() calls is the common case — is
   * not lost for good. Same handshake as StickyManager.onRendererReady /
   * "sticky:ready"; unlike a task note, this window's FIRST paint already
   * comes from the URL query string it was opened with (see
   * ./meeting-invite-window.ts), so this only ever needs to cover the
   * update path, not the initial one.
   *
   * A no-op if `callId` is not the invite currently open (a stale ready from
   * a popup already replaced or dismissed).
   */
  onRendererReady(callId: string): void {
    if (this.current !== callId) return;
    if (!this.win || this.win.isDestroyed()) return;
    if (!this.latestInvite || this.latestInvite.callId !== callId) return;
    this.win.webContents.send("meeting-invite:update", this.latestInvite);
  }

  /** The invite popup's own BrowserWindow right now, or undefined when none
   *  is open — lets main/index.ts verify an inbound meeting-invite:act/
   *  meeting-invite:ready IPC actually came from the popup this manager owns,
   *  the same way MeetingWindowManager.all() lets meeting-window:status
   *  verify ITS sender. */
  currentWindow(): BrowserWindow | undefined {
    return this.win && !this.win.isDestroyed() ? this.win : undefined;
  }

  private open(invite: MeetingInvite): void {
    this.closeCurrent();
    this.current = invite.callId;
    this.latestInvite = invite;

    const win = createMeetingInviteWindow(invite);
    win.on("closed", () => {
      if (this.win === win) {
        this.win = null;
        this.current = null;
        this.latestInvite = null;
      }
    });

    this.win = win;
    if (this.dismissTimer) clearTimeout(this.dismissTimer);
    const ms = invite.ringing ? RINGING_BACKSTOP_MS : AUTO_DISMISS_MS;
    this.dismissTimer = setTimeout(() => this.dismiss(invite.callId), ms);
  }

  private closeCurrent(): void {
    if (this.dismissTimer) {
      clearTimeout(this.dismissTimer);
      this.dismissTimer = null;
    }
    if (this.win && !this.win.isDestroyed()) this.win.close();
    this.win = null;
    this.current = null;
    this.latestInvite = null;
  }

  /** Quit teardown — same shape as StickyManager.destroyAll(). */
  destroy(): void {
    if (this.dismissTimer) {
      clearTimeout(this.dismissTimer);
      this.dismissTimer = null;
    }
    if (this.win && !this.win.isDestroyed()) this.win.destroy();
    this.win = null;
    this.current = null;
    this.latestInvite = null;
  }
}
