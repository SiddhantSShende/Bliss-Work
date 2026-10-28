/**
 * Where the WhatsApp-style long-press popup goes: the reaction bar above the pressed message, the action menu
 * below it, everything kept inside the safe screen area. Pure, so every edge case is tested.
 *
 * All numbers are in window coordinates (what `measureInWindow` returns).
 */
export interface Rect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface MenuLayoutInput {
  window: { width: number; height: number };
  /** System bars / notch: the popup never enters these. */
  insets: { top: number; bottom: number };
  /** The pressed message, as measured. */
  anchor: Rect;
  /** The pressed message is the signed-in user's own (right-aligned). */
  mine: boolean;
  bar: { width: number; height: number };
  menu: { width: number; height: number };
  /** Space between message and bar/menu. */
  gap?: number;
  /** Minimum distance from the screen edges. */
  margin?: number;
  /** A message taller than the room left is cut to at least this. */
  minMessageHeight?: number;
}

export interface MenuLayout {
  /** Top of the (possibly moved) copy of the message. */
  messageTop: number;
  /** Set when the message is taller than the room: the copy is clipped to this. */
  messageMaxHeight: number | undefined;
  bar: { left: number; top: number };
  menu: { left: number; top: number };
}

const clamp = (v: number, lo: number, hi: number) => Math.min(Math.max(v, lo), Math.max(lo, hi));

/** Left edge for a popup of `width`: aligned to the message's own side, then pulled back inside the screen. */
export function alignedLeft(anchor: Rect, mine: boolean, width: number, windowWidth: number, margin: number): number {
  const wanted = mine ? anchor.x + anchor.width - width : anchor.x;
  return clamp(wanted, margin, windowWidth - width - margin);
}

export function computeMenuLayout(i: MenuLayoutInput): MenuLayout {
  const gap = i.gap ?? 8;
  const margin = i.margin ?? 8;
  const minMessage = i.minMessageHeight ?? 64;
  const top = i.insets.top + margin;
  const bottom = i.window.height - i.insets.bottom - margin;
  const room = bottom - top;

  const barW = Math.min(i.bar.width, i.window.width - margin * 2);
  const menuW = Math.min(i.menu.width, i.window.width - margin * 2);

  // The group is bar + message + menu stacked with gaps; if it cannot fit, the message is clipped.
  const chrome = i.bar.height + i.menu.height + gap * 2;
  let messageHeight = i.anchor.height;
  let messageMaxHeight: number | undefined;
  if (chrome + messageHeight > room) {
    messageMaxHeight = Math.max(minMessage, room - chrome);
    messageHeight = messageMaxHeight;
  }

  // Ideal: bar sits right above the message, menu right below. Then slide the whole group inside the safe area.
  let groupTop = i.anchor.y - gap - i.bar.height;
  const groupHeight = chrome + messageHeight;
  groupTop = clamp(groupTop, top, bottom - groupHeight);

  const messageTop = groupTop + i.bar.height + gap;
  return {
    messageTop,
    messageMaxHeight,
    bar: { left: alignedLeft(i.anchor, i.mine, barW, i.window.width, margin), top: groupTop },
    menu: { left: alignedLeft(i.anchor, i.mine, menuW, i.window.width, margin), top: messageTop + messageHeight + gap },
  };
}
