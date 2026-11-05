/**
 * Separates meaningful pointer movement from incidental movement.
 *
 * Feed it the per-event DELTA (`PointerEvent.movementX/Y`, or the difference of
 * two positions). It tracks how far the pointer has actually MOVED inside a short
 * window — the extent of its excursion, not the length of its path — and says
 * "meaningful" once that extent clears a threshold, then re-arms.
 *
 * Extent, not path length, because path length is exactly what jitter inflates:
 * a sensor oscillating ±1 px a thousand times a second travels hundreds of
 * pixels while going nowhere. Its extent stays at 2 px. A person moving the
 * pointer, by contrast, covers dozens of pixels of extent in a fraction of a
 * second. (Circling a pointer in place is the one thing this under-reports, and
 * a person doing that is rarely doing it for long without a click or a key.)
 *
 * Privacy: the offsets are relative to where the window began and are discarded
 * when it ends. No absolute coordinates, no path, no history — there is nothing
 * here to leak, and nothing that could be reconstructed into a movement trace.
 */
export class PointerFilter {
  private windowStart = 0;
  private x = 0;
  private y = 0;
  private minX = 0;
  private maxX = 0;
  private minY = 0;
  private maxY = 0;

  constructor(
    private readonly minExtentPx: number,
    private readonly windowMs: number,
  ) {}

  /** True when this event completes a meaningful movement. */
  step(dx: number, dy: number, at: number): boolean {
    if (!Number.isFinite(dx) || !Number.isFinite(dy)) return false;
    if (at - this.windowStart > this.windowMs || at < this.windowStart) this.rearm(at);
    this.x += dx;
    this.y += dy;
    if (this.x < this.minX) this.minX = this.x;
    else if (this.x > this.maxX) this.maxX = this.x;
    if (this.y < this.minY) this.minY = this.y;
    else if (this.y > this.maxY) this.maxY = this.y;
    if (Math.max(this.maxX - this.minX, this.maxY - this.minY) < this.minExtentPx) return false;
    this.rearm(at);
    return true;
  }

  reset(): void {
    this.rearm(0);
  }

  private rearm(at: number): void {
    this.windowStart = at;
    this.x = this.y = 0;
    this.minX = this.maxX = this.minY = this.maxY = 0;
  }
}
