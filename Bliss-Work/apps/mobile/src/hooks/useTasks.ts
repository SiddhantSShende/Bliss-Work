import { Alert } from 'react-native';
import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { StickyTaskDTO } from '@taskboard/shared';
import { useRuntime } from '@taskboard/app/lib/runtime';
import { errorText } from '@taskboard/app/lib/errorText';
import { useSession } from '@taskboard/app/store/session';
import { qk } from './queryKeys';
import type { CreateTaskBody } from '../lib/taskCompose';

/** Server page size for the tasks I created (the API's own default; its cap is 100). */
export const SENT_PAGE_SIZE = 50;

/** Tasks assigned to me, ALL pages (`taskAssigned` walks them itself). Home's "Pending Tasks" and
 *  "Recent Tasks" read the same query, and the websocket task events invalidate it. */
export function useTasks() {
  const { api } = useRuntime();
  const assigned = useQuery({ queryKey: qk.tasksAssigned, queryFn: () => api.taskAssigned() });
  return { assigned };
}

/**
 * Tasks I created, paged by the SERVER (`limit`/`offset`, like web's My Tasks board), with
 * assignees who ignored them included so the Ignored filter is real. The key is a child of
 * `qk.tasksSent`, so the websocket bridge's prefix invalidation (and every action that
 * invalidates `qk.tasksSent`) refreshes it. `fetchNextPage` is what "load more" calls.
 */
export function useSentTasks() {
  const { api } = useRuntime();
  return useInfiniteQuery({
    queryKey: [...qk.tasksSent, 'paged'] as const,
    queryFn: ({ pageParam }) => api.tasksSent({ limit: SENT_PAGE_SIZE, offset: pageParam, includeIgnored: true }),
    initialPageParam: 0,
    getNextPageParam: (last, all) => (last.length < SENT_PAGE_SIZE ? undefined : all.reduce((n, page) => n + page.length, 0)),
  });
}

/** My scheduled and recurring task definitions (the "Scheduled" filter). Under `qk.tasksSent`, so realtime refreshes it. */
export function useTaskSchedules() {
  const { api } = useRuntime();
  return useQuery({ queryKey: [...qk.tasksSent, 'schedules'] as const, queryFn: () => api.taskSchedules() });
}

export function useTaskDetail(taskId: string | undefined) {
  const { api } = useRuntime();
  return useQuery({
    queryKey: qk.taskDetail(taskId ?? ''),
    queryFn: () => api.taskDetail(taskId!),
    enabled: Boolean(taskId),
  });
}

/** Refresh everything that shows a task, after any change to it. */
function refreshTask(qc: ReturnType<typeof useQueryClient>, taskId: string) {
  void qc.invalidateQueries({ queryKey: qk.tasksAssigned });
  void qc.invalidateQueries({ queryKey: qk.tasksSent });
  // An open Task Details screen must show the new state, not the one it loaded.
  void qc.invalidateQueries({ queryKey: qk.taskDetail(taskId) });
}

/**
 * Run one or more of my own assignment's backend calls, in order — `api.taskAction`, which
 * mints its own idempotency key per call. A single step is the usual case. Two steps is
 * "Complete" on a task I haven't acknowledged yet: the server only opens Complete/Leave after
 * the acknowledgement, so it is done for me first. If the second step fails after the first
 * succeeded, the lists are still refreshed (in `onSettled`) so the screen shows the real state.
 */
export function useTaskSteps() {
  const { api } = useRuntime();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async ({ taskId, steps }: { taskId: string; steps: readonly ('acknowledge' | 'complete' | 'ignore' | 'leave')[] }) => {
      for (const step of steps) await api.taskAction(taskId, step);
    },
    onSettled: (_data, _error, { taskId }) => refreshTask(qc, taskId),
    onError: (e) => {
      Alert.alert("Couldn't update task", errorText(e));
    },
  });
}

/** My assignment as it reads once acknowledged — what the server will answer, so the screen can show it before it does. */
export function asAcknowledged(t: StickyTaskDTO, taskId: string, at: string, meId: string | undefined): StickyTaskDTO {
  if (t.taskId !== taskId || t.myStatus !== 'SENT') return t;
  return {
    ...t,
    myStatus: 'ACKNOWLEDGED',
    acknowledgedAt: at,
    actions: ['COMPLETE', 'LEAVE'],
    participants: t.participants.map((p) => (p.userId === meId && p.status === 'SENT' ? { ...p, status: 'ACKNOWLEDGED' as const } : p)),
  };
}

/**
 * The assignee acknowledges a task that was assigned (or reassigned) to them — the server's own
 * `POST /tasks/{id}/assignees/me/acknowledge`. The server works out who is asking from the signed-in token and
 * only ever touches the caller's own assignment, so nothing about the user is sent. It is idempotent, so a retry
 * after a dropped response is safe.
 *
 * The lists and the open details screen switch to "Acknowledged" straight away; if the server refuses (or the
 * network fails) they are put back exactly as they were and the reason is shown, and either way they are then
 * refetched so what stays on screen is what the server holds. The success message is shown only once the
 * server has confirmed.
 */
export function useAcknowledgeTask() {
  const { api } = useRuntime();
  const qc = useQueryClient();
  const me = useSession((s) => s.user?.id);
  return useMutation({
    mutationFn: ({ taskId }: { taskId: string }) => api.taskAction(taskId, 'acknowledge'),
    onMutate: async ({ taskId }) => {
      await Promise.all([qc.cancelQueries({ queryKey: qk.tasksAssigned }), qc.cancelQueries({ queryKey: qk.taskDetail(taskId) })]);
      const list = qc.getQueryData<StickyTaskDTO[]>(qk.tasksAssigned);
      const detail = qc.getQueryData<StickyTaskDTO>(qk.taskDetail(taskId));
      const at = new Date().toISOString();
      if (list) qc.setQueryData<StickyTaskDTO[]>(qk.tasksAssigned, list.map((t) => asAcknowledged(t, taskId, at, me)));
      if (detail) qc.setQueryData<StickyTaskDTO>(qk.taskDetail(taskId), asAcknowledged(detail, taskId, at, me));
      return { list, detail };
    },
    onSuccess: () => {
      Alert.alert('Acknowledged', 'You have acknowledged this task.');
    },
    onError: (e, { taskId }, ctx) => {
      if (ctx?.list) qc.setQueryData(qk.tasksAssigned, ctx.list);
      if (ctx?.detail) qc.setQueryData(qk.taskDetail(taskId), ctx.detail);
      Alert.alert("Couldn't acknowledge", `${errorText(e)}\n\nNothing was changed — you can try again.`);
    },
    onSettled: (_data, _error, { taskId }) => refreshTask(qc, taskId),
  });
}

/**
 * The assignee ignores (declines) a task that was assigned or reassigned to them — the server's own
 * `POST /tasks/{id}/assignees/me/ignore`. As with acknowledging, the server works out who is asking from the
 * signed-in token and only ever touches the caller's own assignment, and it is idempotent.
 *
 * Ignore is NOT a delete: the assignment becomes Ignored and the task stays with the person who created it. So
 * nothing is removed from the screen until the server has confirmed; on a refusal or a dropped connection the lists
 * are left exactly as they were and the reason is shown. Either way they are then refetched.
 */
export function useIgnoreTask() {
  const { api } = useRuntime();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ taskId }: { taskId: string }) => api.taskAction(taskId, 'ignore'),
    onSuccess: () => {
      Alert.alert('Task ignored', 'You declined this task. It stays with the person who assigned it.');
    },
    onError: (e) => {
      Alert.alert("Couldn't ignore this task", `${errorText(e)}\n\nNothing was changed — you can try again.`);
    },
    onSettled: (_data, _error, { taskId }) => refreshTask(qc, taskId),
  });
}

/** The creator removes one assignee whose assignment is still open — `api.withdrawTaskParticipant`, as web's board does. */
export function useWithdrawAssignee() {
  const { api } = useRuntime();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ taskId, userId }: { taskId: string; userId: string }) => api.withdrawTaskParticipant(taskId, userId),
    onSettled: (_data, _error, { taskId }) => refreshTask(qc, taskId),
    onError: (e) => {
      Alert.alert("Couldn't withdraw", errorText(e));
    },
  });
}

/**
 * The creator hands a COMPLETED task back to the people who completed it — `api.reassignTask`, web's
 * "Reassign". There is no body: task-svc restores exactly those assignments (SENT again), checks that the caller
 * is the allocator and that the task really is completed, and answers 409 when someone already reopened it. The
 * lists refresh after a failure too, since a refusal usually means the screen was stale.
 */
export function useReassignTask() {
  const { api } = useRuntime();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ taskId }: { taskId: string }) => api.reassignTask(taskId),
    onSuccess: ({ reassignedUserIds }) => {
      const n = reassignedUserIds.length;
      Alert.alert('Task reassigned', n === 1 ? 'It was sent back to 1 person.' : `It was sent back to ${n} people.`);
    },
    onSettled: (_data, _error, { taskId }) => refreshTask(qc, taskId),
    onError: (e) => {
      Alert.alert("Couldn't reassign this task", errorText(e));
    },
  });
}

/** The creator writes (or edits) their review of one assignee who completed the task — `api.reviewTask`. The server enforces who and when. */
export function useReviewTask() {
  const { api } = useRuntime();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ taskId, assigneeId, text, rating }: { taskId: string; assigneeId: string; text: string; rating: number | null }) =>
      api.reviewTask(taskId, assigneeId, { text: text.trim(), rating }),
    onSettled: (_data, _error, { taskId }) => refreshTask(qc, taskId),
    onError: (e) => {
      Alert.alert("Couldn't save the review", errorText(e));
    },
  });
}

/** Add people and/or channels to a task I created — `api.addTaskParticipants`, the same call web's task board makes. */
export function useAddTaskPeople() {
  const { api } = useRuntime();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ taskId, userIds, channelIds }: { taskId: string; userIds?: string[]; channelIds?: string[] }) =>
      api.addTaskParticipants(taskId, { userIds, channelIds }),
    onSuccess: (_result, { taskId }) => refreshTask(qc, taskId),
    onError: (e) => {
      Alert.alert("Couldn't add people", errorText(e));
    },
  });
}

/** Create a task — the same `api.createTask` web's CreateTaskDialog uses: people and/or channels (everyone in a
 *  chosen channel is added by the server), now, scheduled or recurring, with an optional deadline. The body is
 *  built by `lib/taskCompose`; empty id lists are dropped here so older callers send exactly what they always did. */
export function useCreateTask() {
  const { api } = useRuntime();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ assigneeIds, channelIds, ...rest }: CreateTaskBody) =>
      api.createTask({ ...rest, ...(assigneeIds?.length ? { assigneeIds } : {}), ...(channelIds?.length ? { channelIds } : {}) }),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: qk.tasksSent });
      // Assigning a task to yourself also puts it in "assigned to me" (web invalidates both).
      void qc.invalidateQueries({ queryKey: qk.tasksAssigned });
    },
  });
}
