/**
 * The decision logic behind the New Task form, kept free of React so it can be tested. It states the
 * same rules web's CreateTaskDialog applies before it sends — title, who it goes to, start moment,
 * recurrence, deadline — and builds the very same `api.createTask` body, so mobile never rejects what
 * the server accepts, or the reverse. task-svc enforces every rule again.
 *
 * Everything works on real `Date` values until the last step: the pickers show "03:16 PM", but what is
 * compared and sent is the instant (with its local UTC offset, `localDateTimeWithOffset`).
 */
import type { ApiClient } from '@taskboard/shared';
import { localDateTimeWithOffset } from '@taskboard/app/lib/taskDates';
import { deadlineProblem, deadlineRequest, type Allocation, type DeadlineForm, type DeadlineKind, type DeadlineProblem, type DeadlineUnit } from '@taskboard/app/lib/taskDeadline';

export type CreateTaskBody = Parameters<ApiClient['createTask']>[0];
export type { Allocation, DeadlineKind, DeadlineUnit };

export type Frequency = 'DAILY' | 'WEEKLY' | 'MONTHLY';
export type EndCondition = 'NO_END' | 'AFTER_OCCURRENCES' | 'ON_DATE';
export type MonthlyRule = 'DAY_OF_MONTH' | 'WEEKDAY_PATTERN';

/** Weekday numbering of the API and task-svc: 0 = Monday … 6 = Sunday (NOT `Date#getDay`, where Sunday is 0). */
export const WEEKDAY_LABELS = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'] as const;
export const ORDINAL_LABELS = ['First', 'Second', 'Third', 'Fourth', 'Fifth'] as const;
export const weekdayIndex = (d: Date): number => (d.getDay() + 6) % 7;

export interface DeadlineDraft {
  kind: DeadlineKind;
  /** AT: the one concrete moment. */
  at: Date;
  /** RELATIVE. Text, so a cleared field can be empty rather than snapping back. */
  amount: string;
  unit: DeadlineUnit;
  /** FIXED: 24-hour "HH:mm", or "" until picked. */
  fixedTime: string;
}

export interface TaskDraft {
  title: string;
  description: string;
  /** Real user ids — the signed-in user's is the real id like anyone else's. */
  peopleIds: readonly string[];
  channelIds: readonly string[];
  allocation: Allocation;
  /** The first (SCHEDULED) or first-occurrence (RECURRING) moment. Unused for NOW. */
  startAt: Date;
  frequency: Frequency;
  interval: string;
  weekdays: readonly number[];
  monthlyRule: MonthlyRule;
  monthlyDay: string;
  monthlyOrdinal: string;
  monthlyWeekday: string;
  endCondition: EndCondition;
  endDate: Date;
  occurrenceCount: string;
  deadline: DeadlineDraft;
}

const pad = (n: number) => String(n).padStart(2, '0');
/** "2026-10-03", local — the form `localDateTimeWithOffset` expects. */
export const toDateStr = (d: Date): string => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
/** "16:00", 24-hour, local. */
export const toTimeStr = (d: Date): string => `${pad(d.getHours())}:${pad(d.getMinutes())}`;

/** The next whole hour after `now` — a sensible, always-future default for a start or deadline. */
export function nextHour(now: number): Date {
  const d = new Date(now);
  d.setMinutes(0, 0, 0);
  d.setHours(d.getHours() + 1);
  return d;
}

/** "HH:mm" -> the hour/minute it names, or null when it is not one. */
export function parseTimeStr(t: string): { hour: number; minute: number } | null {
  const m = /^(\d{2}):(\d{2})$/.exec(t);
  if (!m) return null;
  const hour = Number(m[1]);
  const minute = Number(m[2]);
  return hour <= 23 && minute <= 59 ? { hour, minute } : null;
}

export function emptyDraft(now: number = Date.now()): TaskDraft {
  const start = nextHour(now);
  return {
    title: '',
    description: '',
    peopleIds: [],
    channelIds: [],
    allocation: 'NOW',
    startAt: start,
    frequency: 'DAILY',
    interval: '1',
    weekdays: [weekdayIndex(start)],
    monthlyRule: 'DAY_OF_MONTH',
    monthlyDay: String(start.getDate()),
    monthlyOrdinal: '1',
    monthlyWeekday: String(weekdayIndex(start)),
    endCondition: 'NO_END',
    endDate: new Date(start.getTime() + 30 * 24 * 60 * 60 * 1000),
    occurrenceCount: '10',
    deadline: { kind: 'NONE', at: new Date(start.getTime() + 24 * 60 * 60 * 1000), amount: '6', unit: 'HOURS', fixedTime: '' },
  };
}

/** The deadline as the shared rules (`@taskboard/app/lib/taskDeadline`) read it. */
export function deadlineForm(d: TaskDraft): DeadlineForm {
  const dl = d.deadline;
  return { kind: dl.kind, date: toDateStr(dl.at), time: toTimeStr(dl.at), amount: dl.amount, unit: dl.unit, fixedTime: dl.fixedTime };
}

export interface TaskErrors {
  title?: string;
  assignee?: string;
  start?: string;
  recurrence?: string;
  endDate?: string;
  deadline?: string;
}

const DEADLINE_MESSAGES: Record<DeadlineProblem, string> = {
  needAt: 'Pick a deadline date and time.',
  notFuture: 'The deadline must be in the future.',
  beforeStart: 'The deadline must be after the start.',
  amount: 'Deadline: enter a whole number of minutes, hours or days (up to 366 days).',
  needFixedTime: 'Pick a time for the deadline.',
  fixedBeforeStart: 'The deadline time must be later than the start time.',
};

/** Every problem with the draft, keyed by the field it belongs to; `{}` when it can be sent. */
export function validateTask(d: TaskDraft, now: number): TaskErrors {
  const errors: TaskErrors = {};
  if (!d.title.trim()) errors.title = 'Give the task a title.';
  if (d.peopleIds.length === 0 && d.channelIds.length === 0) errors.assignee = 'Pick at least one person or channel.';

  const startIso = d.allocation === 'NOW' ? null : localDateTimeWithOffset(toDateStr(d.startAt), toTimeStr(d.startAt));
  if (d.allocation !== 'NOW' && (!startIso || Date.parse(startIso) <= now)) {
    errors.start = d.allocation === 'SCHEDULED' ? 'Pick a start date and time in the future.' : 'Pick a first occurrence in the future.';
  }

  if (d.allocation === 'RECURRING') {
    if (d.frequency === 'WEEKLY' && d.weekdays.length === 0) errors.recurrence = 'Pick at least one weekday.';
    const day = Number(d.monthlyDay);
    if (d.frequency === 'MONTHLY' && d.monthlyRule === 'DAY_OF_MONTH' && !(Number.isInteger(day) && day >= 1 && day <= 31)) {
      errors.recurrence = 'Day of month must be between 1 and 31.';
    }
    const count = Number(d.occurrenceCount);
    if (d.endCondition === 'AFTER_OCCURRENCES' && !(Number.isInteger(count) && count >= 1)) errors.recurrence = 'Occurrences must be a whole number, at least 1.';
    // Web: the end date (read at 00:00) must be after the first occurrence.
    if (d.endCondition === 'ON_DATE' && (!startIso || Date.parse(`${toDateStr(d.endDate)}T00:00:00`) <= Date.parse(startIso))) {
      errors.endDate = 'The end date must be after the first occurrence.';
    }
  }

  const problem = deadlineProblem(deadlineForm(d), d.allocation, { date: toDateStr(d.startAt), time: toTimeStr(d.startAt) }, now);
  if (problem) errors.deadline = DEADLINE_MESSAGES[problem];
  return errors;
}

/** The first problem in the order the form is laid out, for the one-line message above the footer. */
export function firstProblem(e: TaskErrors): string | null {
  return e.title ?? e.assignee ?? e.start ?? e.recurrence ?? e.endDate ?? e.deadline ?? null;
}

/**
 * The `api.createTask` body — the same shape web's CreateTaskDialog sends. People and channels are sent
 * together (ONE request, ONE task); empty groups are omitted, as are the fields of other allocations.
 * Call only with a draft `validateTask` accepted.
 */
export function buildTaskRequest(d: TaskDraft): CreateTaskBody {
  const { deadlineAt, recurrenceDeadline } = deadlineRequest(deadlineForm(d), d.allocation);
  const startAt = localDateTimeWithOffset(toDateStr(d.startAt), toTimeStr(d.startAt))!;
  return {
    // taskTitle is the task's own heading; `title` is the project it is filed under (this form has one field for both).
    taskTitle: d.title.trim(),
    title: d.title.trim(),
    description: d.description.trim(),
    allocation: d.allocation,
    ...(d.peopleIds.length > 0 ? { assigneeIds: [...d.peopleIds] } : {}),
    ...(d.channelIds.length > 0 ? { channelIds: [...d.channelIds] } : {}),
    ...(d.allocation === 'SCHEDULED' ? { scheduledFor: startAt } : {}),
    ...(d.allocation === 'RECURRING'
      ? {
          recurrence: {
            startAt,
            frequency: d.frequency,
            interval: Math.max(1, Number(d.interval) || 1),
            ...(d.frequency === 'WEEKLY' ? { weekdays: [...d.weekdays].sort((a, b) => a - b) } : {}),
            ...(d.frequency === 'MONTHLY'
              ? d.monthlyRule === 'DAY_OF_MONTH'
                ? { monthlyRule: d.monthlyRule, monthlyDay: Number(d.monthlyDay) }
                : { monthlyRule: d.monthlyRule, monthlyOrdinal: Number(d.monthlyOrdinal), monthlyWeekday: Number(d.monthlyWeekday) }
              : {}),
            endCondition: d.endCondition,
            ...(d.endCondition === 'ON_DATE' ? { endAt: localDateTimeWithOffset(toDateStr(d.endDate), toTimeStr(d.startAt))! } : {}),
            ...(d.endCondition === 'AFTER_OCCURRENCES' ? { occurrenceCount: Number(d.occurrenceCount) } : {}),
            ...(recurrenceDeadline ? { deadline: recurrenceDeadline } : {}),
          },
        }
      : {}),
    ...(deadlineAt ? { deadlineAt } : {}),
  };
}
