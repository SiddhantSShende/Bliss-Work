/**
 * Fixed synthetic geometry key for the single carousel container, in the same
 * `sticky-state.ts` geometry map that used to hold one entry per taskId. One
 * widget now, one entry — no schema change needed (StickyGeometry already has
 * every field a container needs), and old per-taskId entries simply stop being
 * written and age out via the existing 30-day GC.
 */
export const CONTAINER_ID = "sticky:tasks";

/**
 * Per-edge clamp margin to keep restored widgets from straddling the work-area
 * boundary by even one pixel (Windows can refuse to show a window whose origin
 * is exactly at the screen edge).
 */
export const SCREEN_PAD = 4;

/** Pill (collapsed) dimensions. Below the window's normal minimums, so the
 *  collapse path must lower setMinimumSize BEFORE resizing (see setCollapsedSize). */
export const PILL_W = 220;
export const PILL_H = 52;
/** Fallback full size if we somehow lack a stored expanded size (mirrors
 *  createStickyWindow's default). */
export const FULL_W = 380;
export const FULL_H = 340;
