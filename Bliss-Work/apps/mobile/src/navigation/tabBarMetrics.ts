/**
 * Geometry of the bottom navigation bar, kept shared so every tab stays aligned.
 *
 * The bar is a floating pill above the bottom edge: five equal slots in a row, about 88% of the screen wide (capped on
 * a tablet, never closer to the screen edge than NAV_HORIZONTAL_INSET). The navigator keeps it IN the layout, below the
 * screens, so content ends above it and nothing can be hidden behind it.
 */

/** Height of the pill itself. */
export const NAV_HEIGHT = 80;
/** How much of the screen width the pill takes, and the most it ever takes (a tablet keeps a phone-sized bar). */
export const NAV_WIDTH_FRACTION = 0.88;
export const NAV_MAX_WIDTH = 480;
/** Space between the pill's rounded ends and the first/last icon slot, so the end highlights never touch them. */
export const NAV_PILL_PADDING = 10;
/** Clear space above the pill (between it and the screen content) and below it (above the system navigation). */
export const NAV_TOP_GAP = 8;
export const NAV_BOTTOM_GAP = 8;
/** The smallest gap between the screen edge and the pill, on a narrow screen. */
export const NAV_HORIZONTAL_INSET = 12;
export const NAV_RADIUS = 999;
/** All five icons are drawn at this one size. */
export const NAV_ICON_SIZE = 26;
export const NAV_ICON_STROKE = 1.8;
/** The fixed circular highlight box each icon sits in. */
export const NAV_ICON_BOX = { width: 52, height: 52 } as const;

/** The pill's width on a screen this wide. */
export const navWidth = (screenWidth: number) => Math.min(screenWidth * NAV_WIDTH_FRACTION, NAV_MAX_WIDTH);

/** The gap between the screen edge and the pill: centres it, and never goes below NAV_HORIZONTAL_INSET. */
export const navSideInset = (screenWidth: number) => Math.max(NAV_HORIZONTAL_INSET, (screenWidth - navWidth(screenWidth)) / 2);
