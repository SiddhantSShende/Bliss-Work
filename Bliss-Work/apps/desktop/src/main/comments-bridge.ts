import { randomUUID } from "node:crypto";

/** How long a floating note's comments request (list/post/replies/reply)
 *  waits on ws-process before giving up — long enough for a slow network,
 *  short enough that the panel's own error state (not a hang) is what the
 *  user sees if the app is offline or signed out. */
const COMMENTS_REQUEST_TIMEOUT_MS = 15_000;

export interface CommentsBridge {
  /**
   * The floating note window has no API client of its own (see ws-process's
   * "comments" case) — relay its comments requests to ws-process, the one
   * process that already holds an authenticated ApiClient, and resolve once
   * its "comments-result" reply (matched by reqId) comes back.
   */
  request(action: string, payload: Record<string, unknown>): Promise<unknown>;
  /** Settle a pending request() once its "comments-result" reply arrives. */
  resolve(reqId: string | undefined, ok: boolean, data: unknown, error?: string): void;
}

/** `post` sends one message to ws-process — injected so this stays independent
 *  of index.ts's wsProc/postToWsProcess wiring. */
export function createCommentsBridge(post: (msg: unknown) => void): CommentsBridge {
  const pending = new Map<
    string,
    { resolve: (data: unknown) => void; reject: (err: Error) => void; timer: ReturnType<typeof setTimeout> }
  >();

  function request(action: string, payload: Record<string, unknown>): Promise<unknown> {
    return new Promise((resolvePromise, reject) => {
      const reqId = randomUUID();
      const timer = setTimeout(() => {
        pending.delete(reqId);
        reject(new Error("comments request timed out"));
      }, COMMENTS_REQUEST_TIMEOUT_MS);
      pending.set(reqId, { resolve: resolvePromise, reject, timer });
      post({ type: "comments", reqId, action, ...payload });
    });
  }

  function resolve(reqId: string | undefined, ok: boolean, data: unknown, error?: string): void {
    const entry = reqId ? pending.get(reqId) : undefined;
    if (!entry || !reqId) return;
    pending.delete(reqId);
    clearTimeout(entry.timer);
    if (ok) entry.resolve(data);
    else entry.reject(new Error(error || "comments request failed"));
  }

  return { request, resolve };
}
