/**
 * Which platforms have the main-process activity tracker — the one that reads
 * the OS's own idle counter (main/activity-tracker.ts).
 *
 * Where it exists, it is the authority on idle and active time, and the
 * renderer must stop accruing its own: the renderer can only see input that
 * lands in its own window, so it reads someone working in another application
 * as idle. Where it does not exist, the renderer's accounting is all there is
 * and must keep running — so this single answer is what main uses to decide
 * whether to build the tracker AND what the preload tells the renderer, and the
 * two can therefore never disagree.
 *
 * Dependency-free (no electron import) so both bundles can use it.
 */
export function hasOsActivityTracking(platform: NodeJS.Platform = process.platform): boolean {
  return platform === "win32";
}

/**
 * Where the OS's own "seconds since last input" counter can be trusted as the
 * cursor-activity engine's source (main/os-input.ts). Windows (GetLastInputInfo)
 * and macOS (CGEventSourceSecondsSinceLastEventType) expose it reliably. Linux
 * does not: Electron reads it through the X11 screensaver extension, which under
 * Wayland is absent or frozen at 0 — a counter stuck at 0 reads as "always
 * active", the worst failure this feature could have. So Linux is excluded and
 * its renderer measures from window events instead, and says so.
 */
export function hasOsInputCounter(platform: NodeJS.Platform = process.platform): boolean {
  return platform === "win32" || platform === "darwin";
}

/** The label activity intervals carry for this OS (see telemetry-svc ACTIVITY_PLATFORMS). */
export function activityPlatformOf(platform: NodeJS.Platform = process.platform): "windows" | "macos" | "linux" {
  return platform === "win32" ? "windows" : platform === "darwin" ? "macos" : "linux";
}
