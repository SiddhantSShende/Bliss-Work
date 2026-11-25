import { useQuery } from "@tanstack/react-query";
import { useRuntime } from "../lib/runtime";

/** How long a meeting this organization may schedule — resolved by the server
 *  from billing, never from anything the client holds. `undefined` while it is
 *  loading or if it could not be read; the server still enforces the real limit
 *  either way, so callers must treat "unknown" as "do not block". */
export function useMeetingLimits() {
  const { api } = useRuntime();
  const q = useQuery({
    queryKey: ["meetings", "limits"] as const,
    queryFn: () => api.meetingLimits(),
    staleTime: 5 * 60_000,
    retry: 1,
  });
  return q.data;
}
