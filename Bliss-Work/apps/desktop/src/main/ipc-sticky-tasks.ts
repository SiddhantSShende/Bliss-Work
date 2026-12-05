import { trustedHandle, trustedOn } from "./ipc-sender";
import type { StickyManager } from "./sticky-manager";
import { isNoteDrag } from "./sticky-resize";
import { isTaskIntent } from "./ipc-validators";
import { openTaskChat } from "./task-chat-open";
import { postToWsProcess } from "./ws-supervisor";
import { focusMain, getMainWindow } from "./main-window-lifecycle";
import type { CommentsBridge } from "./comments-bridge";

export interface StickyTaskIpcDeps {
  sticky: StickyManager;
  updateTray(): void;
  commentsBridge: CommentsBridge;
}

/** IPC for the floating task-carousel widget: pin/unpin, navigation,
 *  collapse/drag, and the comments relay its CommentsPanel has no API
 *  client of its own to make directly. */
export function registerStickyTaskIpc(deps: StickyTaskIpcDeps): void {
  trustedOn("task:intent", (_e, intent: unknown) => {
    if (!isTaskIntent(intent)) {
      console.error("[sticky] task:intent ignored — invalid payload");
      return;
    }
    postToWsProcess({ type: "intent", ...intent });
  });
  // Pin an acknowledged task to the desktop as a locked sticky note. Returns the
  // authoritative pinned set (+ refusal reason) so the renderer reflects reality.
  trustedHandle("task:pin", (_e, taskId: unknown) => {
    if (typeof taskId !== "string" || !taskId) {
      return { ok: false, reason: "invalid", pinned: deps.sticky.listPinned() };
    }
    try {
      const res = deps.sticky.pin(taskId);
      deps.updateTray();
      return res;
    } catch (err) {
      console.error("[sticky] task:pin failed", err);
      return { ok: false, reason: "invalid", pinned: deps.sticky.listPinned() };
    }
  }, () => ({ ok: false, reason: "invalid", pinned: [] })); // untrusted sender: refuse, and do not reveal the pinned set
  trustedHandle("task:list-pinned", () => {
    try {
      return deps.sticky.listPinned();
    } catch (err) {
      console.error("[sticky] task:list-pinned failed", err);
      return [];
    }
  }, () => []);
  // Unpin a task from the desktop popup. Sent ONLY by the note's own Unpin button
  // — not by opening the task, which is reading it, not dealing with it. The
  // unpin is written to sticky-svc, so it holds across server pushes, restarts and
  // devices (and is reversible: the user can pin the task again); the task itself
  // is untouched and stays in the in-app Tasks list.
  trustedOn("sticky:unpin", (_e, taskId: unknown) => {
    if (typeof taskId !== "string" || !taskId) return;
    try {
      deps.sticky.unpin(taskId);
      deps.updateTray();
    } catch (err) {
      console.error("[sticky] sticky:unpin failed", err);
    }
    // Local first, so the note goes the instant the button is pressed; then make
    // it durable and shared. ws-process owns the API client and the retries, and
    // re-reads afterwards so the mirror settles on server truth.
    postToWsProcess({ type: "pin-write", taskId, pinned: false });
  });
  // The note's Chat button: the sticky overlay has no router of its own, so
  // bring the main window forward and tell IT to open this task's discussion.
  trustedOn("sticky:open-chat", (_e, taskId: unknown) => {
    if (typeof taskId !== "string" || !taskId) return;
    openTaskChat({ taskId }, focusMain, getMainWindow);
  });
  // The carousel window's renderer has subscribed to "sticky:tasks" and is
  // ready for the current page. Re-push it so a did-finish-load push that
  // raced ahead of the renderer's IPC listener registration can't strand the
  // note on "Loading…".
  trustedOn("sticky:ready", () => {
    try {
      deps.sticky.onRendererReady();
    } catch (err) {
      console.error("[sticky] sticky:ready failed", err);
    }
  });
  // Page the carousel to the next/previous pinned task (from the note's own
  // nav arrows).
  trustedOn("sticky:next", () => {
    try {
      deps.sticky.next();
    } catch (err) {
      console.error("[sticky] sticky:next failed", err);
    }
  });
  trustedOn("sticky:prev", () => {
    try {
      deps.sticky.prev();
    } catch (err) {
      console.error("[sticky] sticky:prev failed", err);
    }
  });
  // Collapse the container to a pill / expand it back (from the note's own renderer).
  trustedOn("sticky:collapse", (_e, p: unknown) => {
    if (!p || typeof p !== "object") return;
    const { collapsed } = p as { collapsed?: unknown };
    if (typeof collapsed !== "boolean") return;
    try {
      deps.sticky.setCollapsed(collapsed);
    } catch (err) {
      console.error("[sticky] sticky:collapse failed", err);
    }
  });
  // Linux only: a press on the note's body or one of its renderer-drawn resize
  // handles (see ./sticky-resize). Main follows the cursor until drag-end.
  trustedOn("sticky:drag-start", (_e, p: unknown) => {
    const drag = p && typeof p === "object" ? (p as { drag?: unknown }).drag : undefined;
    if (!isNoteDrag(drag)) return;
    try {
      deps.sticky.beginDrag(drag);
    } catch (err) {
      console.error("[sticky] sticky:drag-start failed", err);
    }
  });
  trustedOn("sticky:drag-end", () => deps.sticky.endDrag());
  // The note's own renderer reporting its resolved theme colour (see
  // StickyManager.setBackgroundColor for why the window needs telling at all).
  trustedOn("sticky:bg", (_e, p: unknown) => {
    if (!p || typeof p !== "object") return;
    const { color } = p as { color?: unknown };
    if (typeof color !== "string" || !color) return;
    try {
      deps.sticky.setBackgroundColor(color);
    } catch (err) {
      console.error("[sticky] sticky:bg failed", err);
    }
  });

  trustedHandle("sticky:comments-list", (_e, taskId: unknown, cursor: unknown, limit: unknown) =>
    deps.commentsBridge.request("list", {
      taskId: requireTaskId(taskId),
      cursor: normalizeCursor(cursor),
      limit: normalizeLimit(limit),
    }),
  );
  trustedHandle("sticky:comments-post", (_e, taskId: unknown, body: unknown) =>
    deps.commentsBridge.request("post", { taskId: requireTaskId(taskId), body: requireBody(body) }),
  );
  trustedHandle("sticky:comments-replies", (_e, taskId: unknown, commentId: unknown, cursor: unknown, limit: unknown) =>
    deps.commentsBridge.request("replies", {
      taskId: requireTaskId(taskId),
      commentId: requireCommentId(commentId),
      cursor: normalizeCursor(cursor),
      limit: normalizeLimit(limit),
    }),
  );
  trustedHandle("sticky:comments-reply-post", (_e, taskId: unknown, commentId: unknown, body: unknown) =>
    deps.commentsBridge.request("reply-post", {
      taskId: requireTaskId(taskId),
      commentId: requireCommentId(commentId),
      body: requireBody(body),
    }),
  );
}

/** Shared payload guards for the sticky:comments-* handlers above — a
 *  malformed call rejects the renderer's invoke() with a clear error instead
 *  of forwarding garbage to ws-process. */
function requireTaskId(taskId: unknown): string {
  if (typeof taskId !== "string" || !taskId) throw new Error("invalid taskId");
  return taskId;
}

function requireCommentId(commentId: unknown): string {
  if (typeof commentId !== "string" || !commentId) throw new Error("invalid commentId");
  return commentId;
}

function requireBody(body: unknown): string {
  if (typeof body !== "string") throw new Error("invalid body");
  return body;
}

function normalizeCursor(cursor: unknown): string | null | undefined {
  return typeof cursor === "string" || cursor === null ? cursor : undefined;
}

function normalizeLimit(limit: unknown): number | undefined {
  return typeof limit === "number" ? limit : undefined;
}
