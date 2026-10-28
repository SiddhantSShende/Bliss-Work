/** Push a small sliding window around `currentIndex`. The manager keeps the
 *  complete visible set for ordering/indexing; only this payload is bounded
 *  so the renderer never mounts every task at once. */
export function carouselWindow<T>(
  visible: readonly T[],
  currentIndex: number,
  windowSize = 5,
): { tasks: T[]; index: number } {
  const start = Math.max(0, Math.min(currentIndex - 2, visible.length - windowSize));
  const end = Math.min(visible.length, start + windowSize);
  return { tasks: visible.slice(start, end), index: currentIndex - start };
}

/**
 * Keep pointing at the same task across a reconcile (one elsewhere got
 * acknowledged, a new one auto-pinned) rather than snapping the carousel
 * back to the first page under the user. Falls back to clamping in range
 * if the previously shown task itself dropped out of the set (hidden,
 * pruned, or the cap demoted it).
 */
export function preserveCarouselPosition<T extends { taskId: string }>(
  prevVisible: readonly T[],
  prevIndex: number,
  nextVisible: readonly T[],
): number {
  const shownId = prevVisible[prevIndex]?.taskId;
  const keptIndex = shownId ? nextVisible.findIndex((t) => t.taskId === shownId) : -1;
  return keptIndex !== -1 ? keptIndex : Math.min(prevIndex, nextVisible.length - 1);
}
