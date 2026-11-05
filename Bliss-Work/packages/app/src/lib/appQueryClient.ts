import { QueryClient } from "@tanstack/react-query";
import { qk } from "./queryKeys";
import {
  backgroundQueryRetryDelay,
  queryRetryDelay,
  shouldRetryBackgroundQuery,
  shouldRetryQuery,
} from "./retryPolicy";

/**
 * Queries nobody is looking at a loading state for: shell badges and polls that
 * refresh themselves anyway. They get the patient background retry budget; every
 * other query is interactive (see lib/retryPolicy for what each budget is).
 * Matched by key PREFIX, so each entry covers its parameterised variants.
 */
const BACKGROUND_KEYS = [qk.unreadCounts, qk.notificationsUnreadCount, qk.availability, qk.presence] as const;

/**
 * The app's single QueryClient.
 *
 * - `refetchOnWindowFocus` is on for queries that are currently in ERROR only.
 *   It used to be off for everything because a focus refetch of every healthy
 *   query on every alt-tab is wasteful; but with retries now bounded, an errored
 *   query is exactly what coming back to the window should heal, and it costs
 *   nothing when nothing has failed.
 * - Mutations never auto-retry: a write may have landed before its response was
 *   lost, and idempotency is the server's job (Idempotency-Key), not a timer's.
 */
export function createAppQueryClient(): QueryClient {
  const client = new QueryClient({
    defaultOptions: {
      queries: {
        staleTime: 10_000,
        refetchOnWindowFocus: (query) => query.state.status === "error",
        retry: shouldRetryQuery,
        retryDelay: queryRetryDelay,
      },
      mutations: { retry: 0 },
    },
  });
  for (const queryKey of BACKGROUND_KEYS) {
    client.setQueryDefaults(queryKey, {
      retry: shouldRetryBackgroundQuery,
      retryDelay: backgroundQueryRetryDelay,
    });
  }
  return client;
}
