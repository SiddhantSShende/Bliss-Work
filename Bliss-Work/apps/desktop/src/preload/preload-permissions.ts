import { ipcRenderer } from "electron";
import { hasLocationSettingsPage } from "../shared/location-settings";
import { hasMediaSettingsPage } from "../shared/media-settings";
import { activityPlatformOf, hasOsActivityTracking, hasOsInputCounter } from "../shared/os-activity";

/** Whether this build can resolve a PRECISE location. False means location
 *  sharing still works but resolves to a city-level IP fix. */
export const hasPreciseLocation = (): Promise<boolean> => ipcRenderer.invoke("geo:precise");

/** Open the OS page where location access for desktop apps is granted.
 *
 *  UNDEFINED on platforms that have no such page (Linux). Absent rather than
 *  a no-op on purpose: the renderer treats this as a capability check and
 *  renders no button at all, which is honest — a Linux desktop has no OS
 *  location provider whose permission could be changed. Takes no argument;
 *  main owns the URL (see shared/location-settings.ts). */
export const openLocationSettings = hasLocationSettingsPage()
  ? (): Promise<boolean> => ipcRenderer.invoke("geo:open-settings")
  : undefined;

/** True where the main process tracks OS-level idle (see
 *  shared/os-activity.ts). The renderer then leaves idle/active accounting to
 *  it instead of accruing its own — see TelemetryBridge. */
export const osActivityTracking = hasOsActivityTracking();

/** Collect the activity spans main has finished since the last call (an app
 *  span or an idle span, each with its start and duration — an executable
 *  name, never a path). Resolves to an empty array where main has no tracker.
 *  Untyped on purpose: the renderer validates what crosses this boundary. */
export const drainActivitySpans = (final = false): Promise<unknown> => ipcRenderer.invoke("activity:drain", final === true);

/** The workspace's tracking switch, as the renderer last read it. `false` stops the
 *  main-process foreground/idle sampler (nothing is collected or uploaded); `true`
 *  lets it run for a signed-in user. The renderer owns the setting; main only obeys. */
export const setActivityCapture = (enabled: boolean): Promise<void> => ipcRenderer.invoke("activity:capture", enabled === true);

/** The OS's seconds-since-last-input plus lock/suspend signals since the last
 *  read (main/os-input.ts). UNDEFINED where that counter is not trustworthy
 *  (Linux) — absent, not a stub, so the renderer measures from window events
 *  there instead. The renderer validates what crosses this boundary. */
export const readOsInput = hasOsInputCounter()
  ? (): Promise<unknown> => ipcRenderer.invoke("activity:os-input")
  : undefined;

/** Which OS this is, for labelling cursor-activity intervals. */
export const activityPlatform = activityPlatformOf();

/** Open the OS page where camera/microphone access for desktop apps is
 *  granted, one per media kind. Same "absent, not a no-op" contract as
 *  openLocationSettings above — see shared/media-settings.ts. */
export const openCameraSettings = hasMediaSettingsPage("camera")
  ? (): Promise<boolean> => ipcRenderer.invoke("media:open-camera-settings")
  : undefined;
export const openMicrophoneSettings = hasMediaSettingsPage("microphone")
  ? (): Promise<boolean> => ipcRenderer.invoke("media:open-microphone-settings")
  : undefined;
