import type { DesktopCapturerSource, Streams } from "electron";

/**
 * What to hand `getDisplayMedia` for one request.
 *
 * System audio is attached ONLY when the renderer asked for audio — which the
 * call UI does solely after the presenter ticks "Share system audio" — so a
 * plain share can never carry sound the user did not opt in to.
 *
 * Electron's `audio: "loopback"` captures the system mix and is Windows-only
 * (see Streams.audio in electron.d.ts); on macOS and Linux Chromium has no
 * loopback capture device to offer, so the request gets a video-only stream and
 * the renderer — which checks for an actual audio track — tells the presenter
 * that system audio is unavailable instead of claiming it is shared. Plain
 * "loopback" rather than "loopbackWithMute": muting the presenter's own
 * speakers for the length of the share would be a surprising side effect.
 */
export function displayMediaStreams(
  video: DesktopCapturerSource | undefined,
  audioRequested: boolean,
  platform: NodeJS.Platform,
): Streams {
  if (!video) return {};
  return audioRequested && platform === "win32" ? { video, audio: "loopback" } : { video };
}
