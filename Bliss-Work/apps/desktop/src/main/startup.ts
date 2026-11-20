import { app, desktopCapturer, session } from "electron";
import { displayMediaStreams } from "./display-media";

/** How long after launch a GPU-process death triggers the hardware-acceleration
 *  safe-mode relaunch below. Scoped to startup only — see installGpuSafeModeGuard. */
const STARTUP_GPU_GUARD_MS = 15_000;
const GPU_SAFE_MODE_FLAG = "--gpu-safe-mode";

/**
 * Chromium's GPU process can die or hang right at startup on some Windows
 * machines — an old/buggy GPU driver, an RDP session, certain VM graphics
 * stacks. When it does, the window still opens but nothing is ever
 * composited into it: it stays at its raw background colour (near-black,
 * see createMainWindow in main-window-factory.ts), and even DevTools fails to
 * open, since DevTools is its own Chromium surface that composites through
 * the SAME GPU process. Nothing throws — index.ts's uncaughtException/
 * unhandledRejection guards never see this — because no JS ever ran; the app
 * just looks dead with a solid black window. If the GPU process goes down
 * within STARTUP_GPU_GUARD_MS of launch, relaunch once with hardware
 * acceleration off rather than leave the user staring at an unresponsive
 * black window with no way to tell why. Scoped to startup only, not the whole
 * app lifetime — a GPU crash after hours of normal use is a different
 * problem, and auto-relaunching mid-meeting would be its own bug.
 * `--gpu-safe-mode` marks the retry so a machine whose GPU keeps crashing
 * even in software mode doesn't relaunch forever.
 */
export function installGpuSafeModeGuard(): void {
  if (process.argv.includes(GPU_SAFE_MODE_FLAG)) {
    app.disableHardwareAcceleration();
    return;
  }
  const onEarlyGpuCrash = (_e: Electron.Event, details: Electron.Details) => {
    if (details.type !== "GPU") return;
    console.error("[main] GPU process gone during startup — relaunching with hardware acceleration disabled");
    app.relaunch({ args: [...process.argv.slice(1), GPU_SAFE_MODE_FLAG] });
    app.exit(0);
  };
  app.on("child-process-gone", onEarlyGpuCrash);
  setTimeout(() => app.removeListener("child-process-gone", onEarlyGpuCrash), STARTUP_GPU_GUARD_MS);
}

/**
 * Screen sharing in a call. getDisplayMedia() is REFUSED outright in
 * Electron unless this handler exists — there is no Chromium picker in an
 * app shell, so the choice of what to capture has to be made here.
 *
 * useSystemPicker hands that choice to the OS on macOS and Windows, which
 * is the right answer wherever it is available: the user picks from the
 * platform's own dialog, with its own thumbnails and its own idea of what
 * an app is allowed to see. Where it is not available (Linux) Electron
 * falls back to this callback, and the primary screen is what it gets —
 * the in-call panel makes a running share impossible to miss, and its Stop
 * button is one click away.
 */
export function installDisplayMediaHandler(): void {
  session.defaultSession.setDisplayMediaRequestHandler(
    (request, callback) => {
      desktopCapturer
        .getSources({ types: ["screen"] })
        .then((sources) => callback(displayMediaStreams(sources[0], request.audioRequested, process.platform)))
        // An empty stream is how this API says "cancelled", which the
        // renderer already treats as a non-event rather than an error.
        .catch(() => callback({}));
    },
    { useSystemPicker: true },
  );
}
