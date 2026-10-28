import type { AssigneeStatus, ScheduledTaskDTO, SentTaskDTO, StickyTaskDTO, TaskAction } from '@taskboard/shared';
import { dayKey } from './meetings';

/**
 * The logic behind the Tasks screens, kept free of React so it can be tested.
 *
 * There are exactly two real task lists on the backend, and everything here is built
 * from them — nothing is invented:
 *   - `StickyTaskDTO`  — tasks ASSIGNED TO me (`taskAssigned`): my own status, the actions
 *     the server currently allows me, who sent it, who else is on it, deadline.
 *   - `SentTaskDTO`    — tasks I CREATED (`tasksSent`): per-assignee statuses, created time.
 * There is no priority, category or attachment on either, so none is shown; and there is
 * no org-wide task list, so "All" means every task I am involved in (both lists, merged).
 */

export type TaskTab = 'all' | 'mine' | 'assigned';
/** A status filter. 'SCHEDULED' is not a task status: it switches the list to the schedules API. */
export type TaskStatusFilter = AssigneeStatus | 'SCHEDULED';

export interface TaskPerson {
  id: string;
  name: string;
}

/** One task, as the list shows it — from my side (assigned), my creator side (sent), or both. */
export interface TaskRow {
  key: string;
  taskId: string;
  title: string;
  description: string;
  /** Who sent it to me, or "You" when I created it. */
  creatorName: string;
  /** The people on it other than me (assignees of a task I sent; the other participants of one sent to me). */
  people: TaskPerson[];
  /** Sort key: when it reached me (assigned) or when I created it (sent). */
  at: string;
  deadlineAt?: string | null;
  missedAt?: string | null;
  /** Present when the task is assigned to me: it has a detail screen and the actions below. */
  assigned?: StickyTaskDTO;
  /** Present when I created it. */
  sent?: SentTaskDTO;
  /** My status — the assigned side's `myStatus`. */
  myStatus?: AssigneeStatus;
  /** For tasks I sent: how far along the assignees are. */
  progress?: { done: number; total: number };
  /** The one status the badge shows. */
  status: AssigneeStatus;
  /** What the server currently lets me do to it (assigned side only). */
  actions: TaskAction[];
}

export type NameOf = (userId: string, fallback: string) => string;

const identity: NameOf = (_id, fallback) => fallback;

const instant = (iso: string | null | undefined): number => {
  const t = iso ? Date.parse(iso) : NaN;
  return Number.isFinite(t) ? t : NaN;
};

/**
 * The single status shown for a task I sent, from its assignees. The rule: all done ->
 * Completed; otherwise the least-advanced live state wins (someone still to acknowledge
 * -> Awaiting; else someone working on it -> Acknowledged); a task with nothing live
 * left reports its worst terminal state (Missed, then Left, then Ignored).
 */
export function rollupStatus(statuses: readonly AssigneeStatus[]): AssigneeStatus {
  if (statuses.length > 0 && statuses.every((s) => s === 'COMPLETED')) return 'COMPLETED';
  for (const s of ['SENT', 'ACKNOWLEDGED', 'MISSED', 'LEFT', 'IGNORED'] as const) {
    if (statuses.includes(s)) return s;
  }
  return statuses.length > 0 ? 'COMPLETED' : 'SENT';
}

/** Merge both lists into one row per task, newest first. A task I sent to myself is ONE row. */
export function buildTaskRows(
  assigned: readonly StickyTaskDTO[] | undefined,
  sent: readonly SentTaskDTO[] | undefined,
  meId: string | undefined,
  nameOf: NameOf = identity,
): TaskRow[] {
  const byId = new Map<string, TaskRow>();

  for (const t of assigned ?? []) {
    if (byId.has(t.taskId)) continue;
    const people = t.participants.filter((p) => p.userId !== meId).map((p) => ({ id: p.userId, name: nameOf(p.userId, p.username) }));
    byId.set(t.taskId, {
      key: `task:${t.taskId}`,
      taskId: t.taskId,
      title: t.title,
      description: t.description,
      creatorName: nameOf(t.senderId, t.senderDisplayName || t.senderUsername),
      people,
      at: t.assignedAt,
      deadlineAt: t.deadlineAt,
      missedAt: t.missedAt,
      assigned: t,
      myStatus: t.myStatus,
      status: t.myStatus,
      actions: t.actions,
    });
  }

  for (const t of sent ?? []) {
    const people = t.assignees.filter((a) => a.assigneeId !== meId).map((a) => ({ id: a.assigneeId, name: nameOf(a.assigneeId, a.assigneeUsername) }));
    const progress = { done: t.assignees.filter((a) => a.status === 'COMPLETED').length, total: t.assignees.length };
    const existing = byId.get(t.taskId);
    if (existing) {
      // Both sides of the same task: keep my assigned view (it has the actions), add the creator side.
      existing.sent = t;
      existing.progress = progress;
      existing.creatorName = 'You';
      const have = new Set(existing.people.map((p) => p.id));
      for (const p of people) if (!have.has(p.id)) existing.people.push(p);
      continue;
    }
    byId.set(t.taskId, {
      key: `task:${t.taskId}`,
      taskId: t.taskId,
      title: t.title,
      description: t.description,
      creatorName: 'You',
      people,
      at: t.createdAt,
      deadlineAt: t.deadlineAt,
      sent: t,
      progress,
      status: rollupStatus(t.assignees.map((a) => a.status)),
      actions: [],
    });
  }

  return [...byId.values()]
    .map((row, i) => ({ row, i, t: instant(row.at) }))
    .sort((a, b) => {
      const an = Number.isNaN(a.t);
      const bn = Number.isNaN(b.t);
      if (an !== bn) return an ? 1 : -1;
      return an ? a.i - b.i : b.t - a.t || a.i - b.i;
    })
    .map((x) => x.row);
}

/** Which rows belong on a tab. */
export function inTab(row: TaskRow, tab: TaskTab): boolean {
  if (tab === 'mine') return row.sent !== undefined;
  if (tab === 'assigned') return row.assigned !== undefined;
  return true;
}

/** Does a row match a status filter, from the side(s) the tab is looking at? */
export function matchesStatus(row: TaskRow, status: AssigneeStatus | null, tab: TaskTab): boolean {
  if (status === null) return true;
  const asAssignee = tab !== 'mine' && row.assigned !== undefined && row.assigned.myStatus === status;
  const asCreator = tab !== 'assigned' && row.sent !== undefined && row.sent.assignees.some((a) => a.status === status);
  return asAssignee || asCreator;
}

/** Does a row involve this person (as creator or as someone on it)? */
export function matchesPerson(row: TaskRow, person: TaskPerson | null): boolean {
  if (person === null) return true;
  if (row.people.some((p) => p.id === person.id)) return true;
  if (row.assigned && row.assigned.senderId === person.id) return true;
  return false;
}

const norm = (s: string) => s.toLocaleLowerCase();

/** Search across title, description, creator and the people on the task. Every word must match somewhere. */
export function matchesQuery(row: TaskRow, query: string): boolean {
  const words = norm(query).split(/\s+/).filter(Boolean);
  if (words.length === 0) return true;
  const haystack = norm([row.title, row.description, row.creatorName, ...row.people.map((p) => p.name)].join('\n'));
  return words.every((w) => haystack.includes(w));
}

export interface TaskFilter {
  tab: TaskTab;
  status: AssigneeStatus | null;
  person: TaskPerson | null;
  query: string;
}

export function filterTaskRows(rows: readonly TaskRow[], f: TaskFilter): TaskRow[] {
  return rows.filter((r) => inTab(r, f.tab) && matchesStatus(r, f.status, f.tab) && matchesPerson(r, f.person) && matchesQuery(r, f.query));
}

/** The people shown in the People filter: everyone on the tab's tasks, most frequent first. */
export function peopleOf(rows: readonly TaskRow[], tab: TaskTab, meId: string | undefined): TaskPerson[] {
  const counts = new Map<string, { person: TaskPerson; n: number }>();
  const add = (p: TaskPerson) => {
    if (p.id === meId) return;
    const e = counts.get(p.id);
    if (e) e.n += 1;
    else counts.set(p.id, { person: p, n: 1 });
  };
  for (const r of rows) {
    if (!inTab(r, tab)) continue;
    r.people.forEach(add);
    if (r.assigned && r.assigned.senderId !== meId && !r.people.some((p) => p.id === r.assigned!.senderId)) add({ id: r.assigned.senderId, name: r.creatorName });
  }
  return [...counts.values()].sort((a, b) => b.n - a.n || a.person.name.localeCompare(b.person.name)).map((e) => e.person);
}

/** The first `count` rows — the list renders in windows so a long task history is never mounted all at once. */
export function windowRows<T>(rows: readonly T[], count: number): T[] {
  return rows.slice(0, Math.max(0, count));
}

// ── calendar ─────────────────────────────────────────────────────────────────

/** The day a task sits on in the calendar: its deadline day if it has one, else the day it arrived. */
export function taskDate(row: TaskRow): { at: string; isDeadline: boolean } {
  return row.deadlineAt && !Number.isNaN(instant(row.deadlineAt)) ? { at: row.deadlineAt, isDeadline: true } : { at: row.at, isDeadline: false };
}

export function tasksByDay(rows: readonly TaskRow[]): Map<string, TaskRow[]> {
  const out = new Map<string, TaskRow[]>();
  for (const r of rows) {
    const t = instant(taskDate(r).at);
    if (Number.isNaN(t)) continue;
    const k = dayKey(new Date(t));
    const list = out.get(k);
    if (list) list.push(r);
    else out.set(k, [r]);
  }
  for (const list of out.values()) list.sort((a, b) => instant(taskDate(a).at) - instant(taskDate(b).at));
  return out;
}

// ── role-based actions ───────────────────────────────────────────────────────

/** The things a person can do to a task, by role. Complete/Leave are the ASSIGNEE's;
 *  Withdraw/Write Review/Reassign are the CREATOR's. */
export type RoleKey = 'acknowledge' | 'ignore' | 'complete' | 'leave' | 'withdraw' | 'review' | 'reassign';

/** Role buttons drawn as the filled, positive action (the rest are outlined). Shared by the card and the details footer. */
export const PRIMARY_ROLE_KEYS: ReadonlySet<RoleKey> = new Set<RoleKey>(['acknowledge', 'complete', 'review']);

/**
 * Where MY assignment stands with the allocator's Reassign (task-svc's `POST /tasks/{id}/reassign`, which sends a
 * completed task back to the people who completed it):
 *  - `null`          — it was never reassigned (or the server is too old to say), so nothing extra is shown;
 *  - `'pending'`     — it was reassigned and I have not acknowledged it yet;
 *  - `'acknowledged'`— it was reassigned and I acknowledged this reassignment.
 * Reassign clears the acknowledgement and puts the row back to SENT, so an acknowledgement on the row always
 * belongs to the CURRENT reassignment — one given for an earlier reopening cannot linger.
 */
export type ReassignState = 'pending' | 'acknowledged' | null;

export function reassignState(t: StickyTaskDTO | undefined): ReassignState {
  if (!t || (t.reassignCount ?? 0) <= 0) return null;
  if (t.myStatus === 'SENT') return 'pending';
  if ((t.myStatus === 'ACKNOWLEDGED' || t.myStatus === 'COMPLETED') && t.acknowledgedAt) return 'acknowledged';
  return null;
}

/** One backend `taskAction` call (kept for `useTaskSteps`). */
export type TaskStep = 'acknowledge' | 'complete' | 'ignore' | 'leave';

/** An assignee a creator action can be aimed at. */
export interface RoleTarget {
  id: string;
  name: string;
  status: AssigneeStatus;
  review?: string | null;
  reviewRating?: number | null;
}

export interface RoleActions {
  /**
   * Whether "Acknowledge" is offered: the server lets me acknowledge my assignment (it is `SENT`) — a task that
   * was just assigned to me, or one the creator reassigned to me (Reassign puts it back to `SENT`).
   */
  acknowledge: boolean;
  /** Whether "Ignore" is offered: the server lets me decline my assignment (it is still `SENT`). Not a delete — the
   *  assignment becomes Ignored and the task stays with the creator. */
  ignore: boolean;
  /** Backend calls Complete runs, in order; undefined = not offered. */
  complete?: TaskStep[];
  /** Backend calls Leave runs; undefined = not offered. */
  leave?: TaskStep[];
  /** Assignees the creator may withdraw (open assignment, not me); [] = Withdraw is not offered. */
  withdraw: RoleTarget[];
  /** Assignees the creator may review (they completed it, not me); [] = Write Review is not offered. */
  review: RoleTarget[];
  /** Whether "Add people" is offered: I created the task AND someone on it still has an open assignment. */
  canAdd: boolean;
  /**
   * Whether "Reassign" is offered: I created the task AND it is Completed as a whole. Reassign is
   * task-svc's `POST /tasks/{id}/reassign` — the allocator hands a finished task back to exactly the
   * people who completed it (no body: nobody can be chosen). Web offers it on the same condition.
   */
  reassign: boolean;
}

export interface RoleButton {
  key: RoleKey;
  label: string;
}

const isOpen = (s: AssigneeStatus) => s === 'SENT' || s === 'ACKNOWLEDGED';

/** Completed as a whole: somebody completed it and nobody is still on it (LEFT / IGNORED / MISSED count
 *  either way). The rule task-svc applies to reassigning, and web's `isCompletedTask`. */
export const isCompletedAsWhole = (statuses: readonly AssigneeStatus[]): boolean => statuses.some((s) => s === 'COMPLETED') && !statuses.some(isOpen);

/**
 * What the signed-in user may do to a task, from their REAL role — decided by user ids, never by names:
 *
 *  - ASSIGNEE (the task is in my assigned list): exactly what the SERVER says my assignment allows, the same
 *    workflow web follows. A task that was just assigned to me — or that the creator Reassigned to me, which puts
 *    it back to `SENT` — offers Acknowledge and Ignore; once acknowledged it offers Complete and Leave. Nothing
 *    is inferred locally (no `reassignCount` needed), so a finished, ignored or left task has no buttons, and
 *    neither has an assignment the creator withdrew me from.
 *  - CREATOR (I created it: it is in my sent list, or its sender is me): Withdraw, Write Review and Reassign.
 *    Withdraw is aimed at an assignee whose assignment is still open, never at me; Write Review at an
 *    assignee who has COMPLETED it (the server accepts reviews only then).
 *  - A creator never gets Complete/Leave, and an assignee never gets Withdraw/Write Review. The one
 *    exception is a task I assigned to MYSELF: I am both, and Complete/Leave are the only way I can
 *    finish my own part of it.
 */
export function roleActions(row: TaskRow, meId: string | undefined): RoleActions {
  const out: RoleActions = { acknowledge: false, ignore: false, withdraw: [], review: [], canAdd: false, reassign: false };

  if (row.assigned) {
    const has = (a: TaskAction) => row.assigned!.actions.includes(a);
    out.acknowledge = has('ACKNOWLEDGE');
    out.ignore = has('IGNORE');
    if (has('COMPLETE')) out.complete = ['complete'];
    if (has('LEAVE')) out.leave = ['leave'];
  }

  const createdByMe = row.sent !== undefined || (meId !== undefined && row.assigned?.senderId === meId);
  if (createdByMe) {
    const nameById = new Map(row.people.map((p) => [p.id, p.name]));
    const assignees: RoleTarget[] = row.sent
      ? row.sent.assignees.map((a) => ({ id: a.assigneeId, name: nameById.get(a.assigneeId) ?? a.assigneeUsername, status: a.status, review: a.review, reviewRating: a.reviewRating }))
      : (row.assigned?.participants ?? []).map((p) => ({ id: p.userId, name: nameById.get(p.userId) ?? p.username, status: p.status }));
    const others = assignees.filter((a) => a.id !== meId);
    out.withdraw = others.filter((a) => isOpen(a.status));
    out.review = others.filter((a) => a.status === 'COMPLETED');
    // Adding people to a task that is finished is not allowed: the server only lets people be added while
    // some assignment is still open (new or acknowledged) — the same rule web applies. A completed (or
    // left / ignored / missed) task therefore never offers it. My own open assignment counts.
    out.canAdd = assignees.some((a) => isOpen(a.status));
    // Judged on ALL of the task's rows (including mine, for a task I assigned to myself), never a subset.
    out.reassign = isCompletedAsWhole(assignees.map((a) => a.status));
  }
  return out;
}

/** The buttons for a task, in display order: the assignee pair first, then the creator pair. Each only when allowed. */
export function roleButtons(r: RoleActions): RoleButton[] {
  const out: RoleButton[] = [];
  if (r.acknowledge) out.push({ key: 'acknowledge', label: 'Acknowledge' });
  if (r.ignore) out.push({ key: 'ignore', label: 'Ignore' });
  if (r.complete) out.push({ key: 'complete', label: 'Complete' });
  if (r.leave) out.push({ key: 'leave', label: 'Leave' });
  if (r.withdraw.length > 0) out.push({ key: 'withdraw', label: 'Withdraw' });
  if (r.review.length > 0) out.push({ key: 'review', label: 'Write Review' });
  if (r.reassign) out.push({ key: 'reassign', label: 'Reassign' });
  return out;
}

/** At most this many action buttons are drawn on a card / in the details footer (two rows of two). Anything
 *  beyond stays one tap away in the ⋮ Quick Actions sheet, which lists every action. */
export const MAX_INLINE_ACTIONS = 4;
export const inlineActions = (buttons: readonly RoleButton[]): RoleButton[] => buttons.slice(0, MAX_INLINE_ACTIONS);

// ── schedules ────────────────────────────────────────────────────────────────

export function matchesScheduleQuery(s: ScheduledTaskDTO, query: string): boolean {
  const words = norm(query).split(/\s+/).filter(Boolean);
  if (words.length === 0) return true;
  const haystack = norm([s.title, s.description, ...s.assignees.map((a) => a.username)].join('\n'));
  return words.every((w) => haystack.includes(w));
}

/** Schedules soonest first (the one that runs next is on top). */
export function sortSchedules(list: readonly ScheduledTaskDTO[]): ScheduledTaskDTO[] {
  return [...list].sort((a, b) => {
    const at = instant(a.nextRunAt);
    const bt = instant(b.nextRunAt);
    const an = Number.isNaN(at);
    const bn = Number.isNaN(bt);
    if (an !== bn) return an ? 1 : -1;
    return an ? 0 : at - bt;
  });
}

const UNIT: Record<string, { adverb: string; unit: string }> = {
  DAILY: { adverb: 'daily', unit: 'day' },
  WEEKLY: { adverb: 'weekly', unit: 'week' },
  MONTHLY: { adverb: 'monthly', unit: 'month' },
};

/** "Repeats daily" / "Repeats every 2 weeks" for a recurring schedule; null for a one-off or an unknown frequency. */
export function describeRecurrence(s: Pick<ScheduledTaskDTO, 'kind' | 'frequency' | 'interval'>): string | null {
  if (s.kind !== 'RECURRING' || !s.frequency) return null;
  const u = UNIT[s.frequency.toUpperCase()];
  if (!u) return null;
  return s.interval && s.interval > 1 ? `Repeats every ${s.interval} ${u.unit}s` : `Repeats ${u.adverb}`;
}

// ── assigning ────────────────────────────────────────────────────────────────

export type PeopleMode = 'all' | 'direct' | 'unread';

/**
 * The People filter on the assign screen: All members, Direct (people I have a conversation
 * with) or Unread (people whose conversation has unread messages). Both come from the real
 * conversations list; with it not loaded yet, Direct/Unread show nobody rather than everybody.
 */
export function filterPeopleByMode<T extends { id: string }>(
  users: readonly T[],
  mode: PeopleMode,
  conversations: readonly { peerId: string; unread: number }[] | undefined,
): T[] {
  if (mode === 'all') return [...users];
  const peers = new Set((conversations ?? []).filter((c) => mode === 'direct' || c.unread > 0).map((c) => c.peerId));
  return users.filter((u) => peers.has(u.id));
}
