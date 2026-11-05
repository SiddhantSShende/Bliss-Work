import { useSyncExternalStore } from "react";
import type { Query, QueryClient } from "@tanstack/react-query";
import { ApiError } from "@taskboard/shared";
import { isTransportError } from "./retryPolicy";

/**
 * What is wrong with the connection right now, if anything?
 *
 * Retries are bounded (lib/retryPolicy), so a module whose requests cannot leave
 * the machine ends in an error state a few seconds after the click — but most
 * modules have no error state of their own, and none of them says WHY. This is
 * the one module-independent answer. It reads two different symptoms and does
 * NOT merge them, because they mean different things and warrant different words:
 *
 *   unreachable  a request got no response at all (`fetch` rejected: offline, DNS,
 *                connection reset). One is enough — the request never left or
 *                never came back, and so will the next.
 *   slow         requests were accepted and then went silent until THIS client's
 *                30 s timer fired. One timeout alone proves nothing: a single
 *                heavy endpoint is slow all by itself, and saying "can't reach the
 *                server" about it would be false. Two or more distinct queries
 *                timing out together is a server (or path) that is not answering.
 *
 * A 408 the SERVER sent is neither (it is an answer), so it counts for nothing here.
 * A query leaves the set the moment it succeeds, is removed, or fails any other way.
 */
export type ConnectionState = "ok" | "unreachable" | "slow";

type Failure = "transport" | "timeout";

/** Timed-out queries needed before "slow" is claimed. */
const SLOW_MIN_QUERIES = 2;

const failing = new Map<string, Failure>();
const listeners = new Set<() => void>();

function emit(): void {
  listeners.forEach((l) => l());
}

/** What kind of connection failure is this query's latest outcome, if any? */
export function failureKind(query: Query): Failure | null {
  const { status, error, fetchStatus, fetchFailureReason } = query.state;
  const err = fetchStatus === "fetching" && fetchFailureReason ? fetchFailureReason : status === "error" ? error : null;
  if (!err) return null;
  if (isTransportError(err)) return "transport";
  if (err instanceof ApiError && err.clientTimeout) return "timeout";
  return null;
}

/** No response at all — the stricter, original meaning. */
export function isUnreachable(query: Query): boolean {
  return failureKind(query) === "transport";
}

export function connectionState(): ConnectionState {
  let timeouts = 0;
  for (const kind of failing.values()) {
    if (kind === "transport") return "unreachable";
    timeouts += 1;
  }
  return timeouts >= SLOW_MIN_QUERIES ? "slow" : "ok";
}

export function installConnectionHealth(client: QueryClient): () => void {
  return client.getQueryCache().subscribe((event) => {
    const id = event.query.queryHash;
    const before = connectionState();
    if (event.type === "removed") failing.delete(id);
    else if (event.type === "updated") {
      const kind = failureKind(event.query);
      if (kind) failing.set(id, kind);
      else failing.delete(id);
    } else return;
    if (before !== connectionState()) emit();
  });
}

/** Re-attempt everything failing for want of a connection — now, not on its backoff timer. */
export function retryConnectionFailures(client: QueryClient): Promise<unknown> {
  return client.refetchQueries({ predicate: (q) => failureKind(q) !== null });
}

export function useConnectionState(): ConnectionState {
  return useSyncExternalStore(
    (cb) => (listeners.add(cb), () => listeners.delete(cb)),
    connectionState,
    () => "ok" as const,
  );
}

/** Test seam. */
export function resetConnectionHealth(): void {
  failing.clear();
  emit();
}
