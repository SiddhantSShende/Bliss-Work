import type { ApiClient } from "@taskboard/shared";

/**
 * The floating note window has no RuntimeProvider/API client of its own (see
 * StickyWidget's doc comment on CommentsPanel) — main forwards its comments
 * requests here, the ONE process that already owns an authenticated
 * ApiClient, and relays the task-svc response back by reqId. Auth/task-access
 * is enforced by task-svc itself (same 404 it already gives the main window
 * for a non-sender/assignee), so this adds no new trust boundary.
 */
export async function handleCommentsRequest(
  api: ApiClient | null,
  m: Record<string, unknown>,
  send: (msg: unknown) => void,
): Promise<void> {
  const reqId = typeof m.reqId === "string" ? m.reqId : "";
  try {
    if (!api) throw new Error("not signed in");
    if (typeof m.taskId !== "string" || !m.taskId) throw new Error("invalid taskId");
    const taskId = m.taskId;
    const cursor = typeof m.cursor === "string" || m.cursor === null ? m.cursor : undefined;
    const limit = typeof m.limit === "number" ? m.limit : undefined;
    let data: unknown;
    switch (m.action) {
      case "list":
        data = await api.taskComments(taskId, { cursor, limit });
        break;
      case "post": {
        if (typeof m.body !== "string") throw new Error("invalid body");
        data = await api.createTaskComment(taskId, m.body);
        break;
      }
      case "replies": {
        if (typeof m.commentId !== "string" || !m.commentId) throw new Error("invalid commentId");
        data = await api.taskCommentReplies(taskId, m.commentId, { cursor, limit });
        break;
      }
      case "reply-post": {
        if (typeof m.commentId !== "string" || !m.commentId) throw new Error("invalid commentId");
        if (typeof m.body !== "string") throw new Error("invalid body");
        data = await api.createTaskCommentReply(taskId, m.commentId, m.body);
        break;
      }
      default:
        throw new Error(`unknown comments action: ${String(m.action)}`);
    }
    send({ type: "comments-result", reqId, ok: true, data });
  } catch (e) {
    send({ type: "comments-result", reqId, ok: false, error: e instanceof Error ? e.message : String(e) });
  }
}
