import { useEffect, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import type { SubscriptionStatusDTO } from "@taskboard/shared";
import { useRuntime } from "./runtime";
import { qk } from "./queryKeys";
import { hasPaidPlan } from "./subscriptionIndicator";

/** The org's subscription status. Cheap and cached; refreshed every few minutes and
 *  whenever a billing notification arrives (queryBridge invalidates `qk.subscription`). */
export function useSubscriptionStatus(enabled = true) {
  const { api } = useRuntime();
  return useQuery({
    queryKey: qk.subscription,
    queryFn: () => api.subscriptionStatus(),
    enabled,
    staleTime: 60_000,
    refetchInterval: 5 * 60_000,
  });
}

export type ReturnPhase = "idle" | "confirming" | "confirmed" | "unconfirmed";

export const POLL_MS = 3_000;
export const FALLBACK_AFTER_MS = 30_000;

/**
 * After AEIV sends the admin back (`?billing=return`) a browser redirect proves
 * NOTHING — only a verified server-to-server event (or AEIV's signed pull API)
 * changes the entitlement. So: poll BlissWork's own status endpoint; if no event
 * has arrived after ~30 s, ask the server to pull AEIV's snapshot once (the same
 * idempotent path an event takes); then report what we know.
 */
export function useReturnConfirmation(active: boolean): ReturnPhase {
  const { api } = useRuntime();
  const qc = useQueryClient();
  const [phase, setPhase] = useState<ReturnPhase>("idle");

  useEffect(() => {
    if (!active) {
      setPhase("idle");
      return;
    }
    let stopped = false;
    let pulled = false;
    setPhase("confirming");
    const started = Date.now();

    // "Confirmed" = AEIV's verified state says a paid plan is running with access.
    // This also covers the webhook arriving BEFORE the admin returned, and a return
    // from "Manage" with nothing changed (already healthy => nothing to wait for).
    // A seat purchase that AEIV has not yet confirmed is NOT confirmed, however healthy the plan looks.
    const changed = (cur: SubscriptionStatusDTO): boolean =>
      hasPaidPlan(cur) && cur.access && (cur.status === "ACTIVE" || cur.status === "RENEWAL_DUE") && !cur.pendingSeatRequest;

    const tick = async () => {
      if (stopped) return;
      try {
        const cur = await api.subscriptionStatus();
        qc.setQueryData(qk.subscription, cur);
        if (changed(cur)) {
          setPhase("confirmed");
          stopped = true;
          return;
        }
      } catch {
        /* keep trying until the deadline */
      }
      if (!pulled && Date.now() - started >= FALLBACK_AFTER_MS) {
        pulled = true;
        try {
          await api.subscriptionRefresh();
          const cur = await api.subscriptionStatus();
          qc.setQueryData(qk.subscription, cur);
          setPhase(changed(cur) ? "confirmed" : "unconfirmed");
        } catch {
          setPhase("unconfirmed");
        }
        stopped = true;
      }
    };

    void tick();
    const id = setInterval(() => void tick(), POLL_MS);
    return () => {
      stopped = true;
      clearInterval(id);
    };
  }, [active, api, qc]);

  return phase;
}
