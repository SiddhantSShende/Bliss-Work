import React, { useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { StickyWidget, type TaskAction } from "@taskboard/app";
import { followStoredLocale, useTranslation } from "@taskboard/app/i18n/windowLocale";
import { Pin, Maximize2, ChevronLeft, ChevronRight } from "lucide-react";
import "@taskboard/ui/styles.css";
import "./index.css";
import { StickyResizeHandles, useManualMove } from "./StickyResizeHandles";
import type { StickyTasksPayload } from "./sticky-window-types";
import { GLASS_SURFACE, useSyncedTheme } from "./sticky-theme";

const VERB: Record<TaskAction, string> = {
  ACKNOWLEDGE: "acknowledge",
  COMPLETE: "complete",
  IGNORE: "ignore",
  LEAVE: "leave",
};

function StickyApp() {
  const mode = useSyncedTheme();
  const glass = GLASS_SURFACE[mode];
  const moveProps = useManualMove();
  const { t } = useTranslation("stickies");
  useEffect(() => {
    document.title = t("window.titles.task");
  }, [t]);
  // The whole floating set + which page is shown — one shared window carries
  // every pinned task now, instead of one window per task.
  const [payload, setPayload] = useState<StickyTasksPayload>({ tasks: [], index: 0 });
  // Initial collapsed state comes from main (restored from persisted geometry).
  const [collapsed, setCollapsed] = useState(window.sticky.collapsed);

  useEffect(() => {
    const off = window.sticky.onTasks(setPayload);
    // Signal readiness ONLY after the listener above is registered, so main
    // re-pushes the carousel even if its did-finish-load push already fired
    // (and was dropped) before this effect ran. Without this the note can
    // hang on "Loading…" forever after acknowledge.
    window.sticky.ready();
    return off;
  }, []);

  const collapse = () => {
    setCollapsed(true);
    window.sticky.setCollapsed(true);
  };
  const expand = () => {
    setCollapsed(false);
    window.sticky.setCollapsed(false);
  };

  const task = payload.tasks[payload.index] ?? null;
  const hasMultiple = payload.tasks.length > 1;

  // Collapsed pill: a small always-on-top bubble. It can be expanded again;
  // expand it to reach Unpin.
  if (collapsed) {
    return (
      <div {...moveProps} className="app-drag flex h-full items-center gap-2 rounded-2xl border border-border bg-surface px-3 shadow-widget">
        <Pin size={15} className="shrink-0 text-accent-ink" />
        <span
          className={`min-w-0 flex-1 truncate text-sm font-medium ${task ? "text-fg" : "text-muted"}`}
        >
          {task ? task.title : t("window.loading")}
        </span>
        <button
          className="app-no-drag rounded-lg p-1 text-muted hover:bg-surface-2 hover:text-fg"
          title={t("window.expand")}
          onClick={expand}
        >
          <Maximize2 size={15} />
        </button>
      </div>
    );
  }

  // Linux only: the OS can't resize this window, so the note draws its own handles.
  const resizeHandles = window.sticky.manualResize ? <StickyResizeHandles /> : null;

  if (!task)
    return (
      <div className="flex h-full items-center justify-center text-sm text-[var(--color-muted)]">
        {t("window.loading")}
        {resizeHandles}
      </div>
    );

  // SENT → unlocked note with ✓ Acknowledge / ✗ Ignore. Once acknowledged it
  // locks to Complete-only (the commitment marker) — same workflow as before.
  //
  // The nav arrows are only rendered — not merely disabled — with one or
  // zero floating tasks, so a single pinned task looks exactly like the old
  // one-note widget, with no dead controls.
  return (
    // Layer 1 — the board: everything around the card (this padding, and the
    // nav-arrow buttons below) sits directly on this div, painted as a
    // translucent water-glass surface (useSyncedTheme/GLASS_SURFACE) rather
    // than any solid colour — on Windows/macOS the window itself is natively
    // transparent (see main/windows.ts), so the real desktop shows through;
    // on Linux the window stays opaque behind this (same platform limitation
    // that keeps resize manual there), so the blur/tint still applies but
    // over the native fallback colour, not the desktop. The card itself
    // (StickyWidget, Layer 2) keeps resolving its own light/dark surface
    // completely independently of this.
    <div
      {...moveProps}
      className="flex h-full items-stretch rounded-xl p-1"
      style={{ background: glass.background, border: glass.border, backdropFilter: "blur(18px) saturate(140%)" }}
    >
      {resizeHandles}
      {/* w-4, no gap: every pixel here comes straight out of the card's own
          width budget (see windows.ts's default width, sized to compensate),
          and the Acknowledge/Ignore row was already once broken by too little
          of it — see StickyWidget's doc comment. */}
      {hasMultiple && (
        <button
          className="app-no-drag flex w-4 shrink-0 items-center justify-center rounded-lg text-muted hover:bg-surface-2 hover:text-fg"
          title={t("window.previousTask")}
          aria-label={t("window.previousTask")}
          onClick={() => window.sticky.prev()}
        >
          <ChevronLeft size={14} />
        </button>
      )}
      <div className="min-w-0 flex-1">
        <StickyWidget
          task={task}
          compact
          locked={task.myStatus === "ACKNOWLEDGED"}
          onCollapse={collapse}
          onUnpin={() => window.sticky.unpin(task.taskId)}
          onAction={(action: TaskAction) => window.sticky.act(task.taskId, VERB[action])}
          onChat={() => window.sticky.openChat(task.taskId)}
        />
      </div>
      {hasMultiple && (
        <button
          className="app-no-drag flex w-4 shrink-0 items-center justify-center rounded-lg text-muted hover:bg-surface-2 hover:text-fg"
          title={t("window.nextTask")}
          aria-label={t("window.nextTask")}
          onClick={() => window.sticky.next()}
        >
          <ChevronRight size={14} />
        </button>
      )}
    </div>
  );
}

// Follow the main window's language (shared localStorage); renders English until
// the catalog lands, then re-renders in place.
void followStoredLocale();

// CommentsPanel (rendered inside StickyWidget) uses react-query, which needs
// a QueryClient in context regardless of how its queryFn actually fetches —
// this window has no RuntimeProvider (see useTaskComments' IPC bridge path),
// but still needs this for the cache/mutation plumbing to work at all.
const queryClient = new QueryClient();

createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <QueryClientProvider client={queryClient}>
      <StickyApp />
    </QueryClientProvider>
  </React.StrictMode>,
);
