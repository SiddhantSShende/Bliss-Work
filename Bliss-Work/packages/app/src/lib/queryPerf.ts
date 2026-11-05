import type { Query, QueryClient } from "@tanstack/react-query";
import { queryFinished, queryStarted } from "./navPerf";
import { shouldRetryBackgroundQuery } from "./retryPolicy";

/**
 * Feeds query lifecycle events into navPerf (see its header for what is recorded).
 *
 * Observes the QueryCache rather than wrapping the API client: every request that
 * matters to a screen goes through a query, and the cache already knows when a
 * fetch started, how many attempts failed inside it, and when it settled.
 *
 * What it will NOT record, by construction: only the query key's first segment,
 * and only if it is a plain identifier. Later segments carry ids and search text;
 * request URLs, headers, tokens and bodies are never visible here at all.
 */
const SAFE_KEY = /^[A-Za-z][A-Za-z0-9_.-]{0,39}$/;

function keyHead(query: Query): string {
  const head = query.queryKey[0];
  return typeof head === "string" && SAFE_KEY.test(head) ? head : "other";
}

/** Badges and polls: nobody is waiting on them, so they must not hold a
 *  navigation "unsettled". Identified by the policy they were given. */
function isBackground(query: Query): boolean {
  return query.options.retry === shouldRetryBackgroundQuery;
}

export function installQueryPerf(client: QueryClient): () => void {
  const open = new Map<string, { startedAt: number; failures: number }>();
  return client.getQueryCache().subscribe((event) => {
    if (event.type !== "updated") return;
    const { query, action } = event;
    const id = query.queryHash;
    switch (action.type) {
      case "fetch":
        if (open.has(id)) return; // a refetch folded into the one already running
        open.set(id, { startedAt: performance.now(), failures: 0 });
        if (!isBackground(query)) queryStarted(id);
        return;
      case "failed": {
        const entry = open.get(id);
        if (entry) entry.failures += 1;
        return;
      }
      case "success":
      case "error": {
        const entry = open.get(id);
        if (!entry) return;
        open.delete(id);
        if (isBackground(query)) return;
        queryFinished(id, keyHead(query), entry.startedAt, action.type === "success", entry.failures);
        return;
      }
    }
  });
}
