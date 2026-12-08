import { ScreenSharePresets, type ScreenShareCaptureOptions, type TrackPublishDefaults } from "livekit-client";

/**
 * The livekit-dependent half of the screen-share tuning (see rtcTuning.ts for why
 * the split exists). Imported ONLY by useCallRoom.ts, which lives in the lazy
 * CallRoom chunk — never import this from the signed-in shell.
 */

/** One fallback layer for viewers who cannot take the full one (small tile,
 *  poor downlink): 720p keeps UI text legible where livekit's own derived
 *  layer (half of the source) does not. */
export const SCREEN_SHARE_FALLBACK_LAYERS = [ScreenSharePresets.h720fps15];

/** The room-level publish defaults for screen shares. Spread into
 *  `publishDefaults`; carries nothing for camera or microphone. */
export const SCREEN_SHARE_PUBLISH_DEFAULTS: Pick<TrackPublishDefaults, "screenShareEncoding" | "screenShareSimulcastLayers"> = {
  screenShareEncoding: ScreenSharePresets.h1080fps30.encoding,
  screenShareSimulcastLayers: SCREEN_SHARE_FALLBACK_LAYERS,
};

/**
 * Capture options for a screen share. `contentHint: "detail"` tells the encoder
 * this is UI/text, to be kept sharp — browsers infer it for getDisplayMedia, but
 * Electron's desktopCapturer path is not guaranteed to, so it is stated.
 */
export function screenShareCaptureOptions(extra?: ScreenShareCaptureOptions): ScreenShareCaptureOptions {
  return { contentHint: "detail", resolution: ScreenSharePresets.h1080fps30.resolution, ...extra };
}
