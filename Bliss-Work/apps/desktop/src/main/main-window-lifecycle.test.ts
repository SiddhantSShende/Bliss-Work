import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

/**
 * macOS-only: hiding the main window into the tray must hide the Dock icon
 * (tray-only mode), and showing it again must restore the Dock icon. See
 * docs/macos/MACOS_RELEASE_DECISION.md (section "Merged record: macOS Release Security Hardening — 2026-11-03") for the audit finding this
 * closes. win32/linux have no `app.dock`, so those platforms must never call
 * it (asserted below via the platform guard, not by running on those OSes).
 */

interface Handlers {
  [event: string]: (...args: unknown[]) => void;
}

interface LifecycleHandlers extends Handlers {
  close: (...args: unknown[]) => void;
  show: (...args: unknown[]) => void;
}

const dock = { hide: vi.fn(), show: vi.fn() };

function makeWindowMock() {
  const handlers: Handlers = {};
  return {
    handlers,
    isVisible: () => false,
    isMinimized: () => false,
    isDestroyed: () => false,
    on: vi.fn((event: string, cb: (...args: unknown[]) => void) => {
      handlers[event] = cb;
    }),
    hide: vi.fn(),
    show: vi.fn(() => handlers.show?.()),
    focus: vi.fn(),
    webContents: { on: vi.fn() },
  };
}

vi.mock("electron", () => ({
  app: { dock },
}));

const windowMock = vi.hoisted(() => ({ win: null as ReturnType<typeof makeWindowMock> | null }));
vi.mock("./windows", () => ({
  createMainWindow: vi.fn(() => windowMock.win),
}));
vi.mock("./updater", () => ({ checkOnWindowFocus: vi.fn() }));
vi.mock("./renderer-load-log", () => ({ logRendererLoadFailures: vi.fn() }));

function testHandlers(win: unknown): LifecycleHandlers {
  return (win as { handlers: LifecycleHandlers }).handlers;
}

async function freshLifecycle(platform: string) {
  vi.resetModules();
  Object.defineProperty(process, "platform", { value: platform });
  const mod = await import("./main-window-lifecycle");
  mod.initMainWindowLifecycle({
    isQuitting: () => false,
    onSessionEnd: vi.fn(),
    chatSticky: { lowerZOrder: vi.fn(), raiseZOrder: vi.fn() } as never,
  });
  return mod;
}

describe("main window / Dock visibility (darwin tray-only mode)", () => {
  const originalPlatform = process.platform;

  beforeEach(() => {
    dock.hide.mockClear();
    dock.show.mockClear();
    windowMock.win = makeWindowMock();
  });

  afterEach(() => {
    Object.defineProperty(process, "platform", { value: originalPlatform });
  });

  it("hides the Dock when the window closes to the tray, on darwin", async () => {
    const { createAndWireMainWindow } = await freshLifecycle("darwin");
    const handlers = testHandlers(createAndWireMainWindow());
    handlers.close({ preventDefault: () => {} });
    expect(dock.hide).toHaveBeenCalledTimes(1);
  });

  it("shows the Dock when the window is shown again, on darwin", async () => {
    const { createAndWireMainWindow } = await freshLifecycle("darwin");
    const handlers = testHandlers(createAndWireMainWindow());
    handlers.close({ preventDefault: () => {} });
    handlers.show();
    expect(dock.show).toHaveBeenCalledTimes(1);
  });

  it("hides the Dock on a hidden auto-start launch, on darwin", async () => {
    const { createAndWireMainWindow } = await freshLifecycle("darwin");
    createAndWireMainWindow(true);
    expect(dock.hide).toHaveBeenCalledTimes(1);
  });

  it("never touches the Dock on win32", async () => {
    const { createAndWireMainWindow } = await freshLifecycle("win32");
    const handlers = testHandlers(createAndWireMainWindow(true));
    handlers.close({ preventDefault: () => {} });
    handlers.show();
    expect(dock.hide).not.toHaveBeenCalled();
    expect(dock.show).not.toHaveBeenCalled();
  });
});
