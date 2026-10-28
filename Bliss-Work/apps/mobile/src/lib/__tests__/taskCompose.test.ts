import { buildTaskRequest, emptyDraft, firstProblem, nextHour, parseTimeStr, toDateStr, toTimeStr, validateTask, weekdayIndex, type TaskDraft } from '../taskCompose';

// A fixed "now": Mon 5 Oct 2026, 10:20 local.
const NOW = new Date(2026, 9, 5, 10, 20, 0).getTime();
const ME = '11111111-1111-4111-8111-111111111111';
const PIYUSH = '22222222-2222-4222-8222-222222222222';
const CH = '33333333-3333-4333-8333-333333333333';

const draft = (patch: Partial<TaskDraft> = {}): TaskDraft => ({ ...emptyDraft(NOW), title: 'Ship it', peopleIds: [PIYUSH], ...patch });
const at = (y: number, mo: number, d: number, h: number, mi = 0) => new Date(y, mo - 1, d, h, mi, 0);

describe('helpers', () => {
  it('formats a local date and 24-hour time', () => {
    expect(toDateStr(at(2026, 10, 3, 16, 5))).toBe('2026-10-03');
    expect(toTimeStr(at(2026, 10, 3, 16, 5))).toBe('16:05');
    expect(toTimeStr(at(2026, 10, 3, 0, 0))).toBe('00:00');
  });
  it('rounds up to the next whole hour (never the current one)', () => {
    expect(nextHour(NOW).getTime()).toBe(at(2026, 10, 5, 11).getTime());
    expect(nextHour(at(2026, 10, 5, 23, 59).getTime()).getTime()).toBe(at(2026, 10, 6, 0).getTime());
  });
  it('numbers weekdays from Monday = 0, the API convention, not Date#getDay', () => {
    expect(weekdayIndex(at(2026, 10, 5, 9))).toBe(0); // Monday
    expect(weekdayIndex(at(2026, 10, 11, 9))).toBe(6); // Sunday
  });
  it('parses HH:mm strictly', () => {
    expect(parseTimeStr('17:30')).toEqual({ hour: 17, minute: 30 });
    expect(parseTimeStr('24:00')).toBeNull();
    expect(parseTimeStr('9:00')).toBeNull();
    expect(parseTimeStr('')).toBeNull();
  });
});

describe('validateTask', () => {
  it('accepts a title with an assignee, Now, no deadline', () => {
    expect(validateTask(draft(), NOW)).toEqual({});
  });
  it('requires a title (whitespace is not one)', () => {
    expect(validateTask(draft({ title: '   ' }), NOW).title).toBeDefined();
  });
  it('requires a person or a channel, and either is enough', () => {
    expect(validateTask(draft({ peopleIds: [] }), NOW).assignee).toBeDefined();
    expect(validateTask(draft({ peopleIds: [], channelIds: [CH] }), NOW)).toEqual({});
  });
  it('rejects a scheduled start that is not in the future, accepts one that is', () => {
    expect(validateTask(draft({ allocation: 'SCHEDULED', startAt: at(2026, 10, 5, 10, 20) }), NOW).start).toBeDefined();
    expect(validateTask(draft({ allocation: 'SCHEDULED', startAt: at(2026, 10, 5, 9) }), NOW).start).toBeDefined();
    expect(validateTask(draft({ allocation: 'SCHEDULED', startAt: at(2026, 10, 5, 10, 21) }), NOW)).toEqual({});
  });
  it('ignores the start entirely for Now', () => {
    expect(validateTask(draft({ allocation: 'NOW', startAt: at(2020, 1, 1, 1) }), NOW)).toEqual({});
  });

  describe('recurring', () => {
    const rec = (patch: Partial<TaskDraft> = {}) => draft({ allocation: 'RECURRING', startAt: at(2026, 10, 6, 9), ...patch });
    it('needs a weekday for a weekly series', () => {
      expect(validateTask(rec({ frequency: 'WEEKLY', weekdays: [] }), NOW).recurrence).toBeDefined();
      expect(validateTask(rec({ frequency: 'WEEKLY', weekdays: [1] }), NOW)).toEqual({});
    });
    it('keeps the day of month within 1..31', () => {
      for (const bad of ['0', '32', '', 'x', '1.5']) expect(validateTask(rec({ frequency: 'MONTHLY', monthlyDay: bad }), NOW).recurrence).toBeDefined();
      expect(validateTask(rec({ frequency: 'MONTHLY', monthlyDay: '31' }), NOW)).toEqual({});
    });
    it('needs at least one occurrence when it ends after N', () => {
      expect(validateTask(rec({ endCondition: 'AFTER_OCCURRENCES', occurrenceCount: '0' }), NOW).recurrence).toBeDefined();
      expect(validateTask(rec({ endCondition: 'AFTER_OCCURRENCES', occurrenceCount: '3' }), NOW)).toEqual({});
    });
    it('needs an end date after the first occurrence when it ends on a date', () => {
      expect(validateTask(rec({ endCondition: 'ON_DATE', endDate: at(2026, 10, 6, 0) }), NOW).endDate).toBeDefined();
      expect(validateTask(rec({ endCondition: 'ON_DATE', endDate: at(2026, 10, 7, 0) }), NOW)).toEqual({});
    });
  });

  describe('deadline', () => {
    const dl = (patch: Partial<TaskDraft['deadline']>) => ({ ...emptyDraft(NOW).deadline, ...patch });
    it('is optional', () => {
      expect(validateTask(draft({ deadline: dl({ kind: 'NONE' }) }), NOW).deadline).toBeUndefined();
    });
    it('must be in the future, and after a scheduled start', () => {
      expect(validateTask(draft({ deadline: dl({ kind: 'AT', at: at(2026, 10, 5, 9) }) }), NOW).deadline).toBeDefined();
      expect(validateTask(draft({ deadline: dl({ kind: 'AT', at: at(2026, 10, 5, 12) }) }), NOW).deadline).toBeUndefined();
      const scheduled = { allocation: 'SCHEDULED' as const, startAt: at(2026, 10, 7, 9) };
      expect(validateTask(draft({ ...scheduled, deadline: dl({ kind: 'AT', at: at(2026, 10, 7, 8) }) }), NOW).deadline).toBeDefined();
      expect(validateTask(draft({ ...scheduled, deadline: dl({ kind: 'AT', at: at(2026, 10, 7, 10) }) }), NOW).deadline).toBeUndefined();
    });
    it('relative deadline needs a positive whole amount within 366 days', () => {
      const rec = { allocation: 'RECURRING' as const, startAt: at(2026, 10, 6, 9) };
      for (const amount of ['', '0', '-1', '1.5', 'abc', '367']) {
        const unit = amount === '367' ? 'DAYS' : 'HOURS';
        expect(validateTask(draft({ ...rec, deadline: dl({ kind: 'RELATIVE', amount, unit }) }), NOW).deadline).toBeDefined();
      }
      expect(validateTask(draft({ ...rec, deadline: dl({ kind: 'RELATIVE', amount: '6', unit: 'HOURS' }) }), NOW).deadline).toBeUndefined();
    });
    it('fixed-time deadline needs a time later than the start time', () => {
      const rec = { allocation: 'RECURRING' as const, startAt: at(2026, 10, 6, 9) };
      expect(validateTask(draft({ ...rec, deadline: dl({ kind: 'FIXED', fixedTime: '' }) }), NOW).deadline).toBeDefined();
      expect(validateTask(draft({ ...rec, deadline: dl({ kind: 'FIXED', fixedTime: '09:00' }) }), NOW).deadline).toBeDefined();
      expect(validateTask(draft({ ...rec, deadline: dl({ kind: 'FIXED', fixedTime: '17:00' }) }), NOW).deadline).toBeUndefined();
    });
    it('a stale one-off deadline does not block a recurring task (it counts as none)', () => {
      const d = draft({ allocation: 'RECURRING', startAt: at(2026, 10, 6, 9), deadline: dl({ kind: 'AT', at: at(2020, 1, 1, 1) }) });
      expect(validateTask(d, NOW).deadline).toBeUndefined();
    });
  });

  it('reports the first problem in form order', () => {
    const e = validateTask(draft({ title: '', peopleIds: [] }), NOW);
    expect(firstProblem(e)).toBe(e.title);
    expect(firstProblem({})).toBeNull();
  });
});

describe('buildTaskRequest', () => {
  it('Now, one person: the older create body plus allocation and the task own title', () => {
    const body = buildTaskRequest(draft({ description: '  details ' }));
    expect(body).toEqual({ taskTitle: 'Ship it', title: 'Ship it', description: 'details', allocation: 'NOW', assigneeIds: [PIYUSH] });
  });
  it('sends the REAL current user id when assigned to yourself — never a label', () => {
    const body = buildTaskRequest(draft({ peopleIds: [ME, PIYUSH] }));
    expect(body.assigneeIds).toEqual([ME, PIYUSH]);
    expect(JSON.stringify(body)).not.toContain('You');
  });
  it('sends people and channels together as one task, omitting an empty group', () => {
    const both = buildTaskRequest(draft({ channelIds: [CH] }));
    expect(both.assigneeIds).toEqual([PIYUSH]);
    expect(both.channelIds).toEqual([CH]);
    const onlyChannel = buildTaskRequest(draft({ peopleIds: [], channelIds: [CH] }));
    expect(onlyChannel).not.toHaveProperty('assigneeIds');
    expect(buildTaskRequest(draft())).not.toHaveProperty('channelIds');
  });
  it('Scheduled: scheduledFor carries the local offset and nothing recurring leaks in', () => {
    const body = buildTaskRequest(draft({ allocation: 'SCHEDULED', startAt: at(2026, 10, 7, 15, 30) }));
    expect(body.allocation).toBe('SCHEDULED');
    expect(body.scheduledFor).toMatch(/^2026-10-07T15:30:00[+-]\d{2}:\d{2}$/);
    expect(body).not.toHaveProperty('recurrence');
  });
  it('Now ignores a leftover start', () => {
    expect(buildTaskRequest(draft({ startAt: at(2026, 10, 7, 15, 30) }))).not.toHaveProperty('scheduledFor');
  });
  it('a one-off deadline becomes deadlineAt', () => {
    const body = buildTaskRequest(draft({ deadline: { ...emptyDraft(NOW).deadline, kind: 'AT', at: at(2026, 10, 9, 17) } }));
    expect(body.deadlineAt).toMatch(/^2026-10-09T17:00:00[+-]\d{2}:\d{2}$/);
  });
  it('Weekly recurrence: weekdays sorted, deadline rule inside recurrence, no top-level deadlineAt', () => {
    const body = buildTaskRequest(
      draft({
        allocation: 'RECURRING',
        startAt: at(2026, 10, 6, 9),
        frequency: 'WEEKLY',
        interval: '2',
        weekdays: [4, 0, 2],
        deadline: { ...emptyDraft(NOW).deadline, kind: 'RELATIVE', amount: '6', unit: 'HOURS' },
      }),
    );
    expect(body.allocation).toBe('RECURRING');
    expect(body.recurrence).toMatchObject({ frequency: 'WEEKLY', interval: 2, weekdays: [0, 2, 4], endCondition: 'NO_END' });
    expect(body.recurrence?.deadline).toMatchObject({ kind: 'RELATIVE', amount: 6, unit: 'HOURS' });
    expect(body).not.toHaveProperty('deadlineAt');
    expect(body).not.toHaveProperty('scheduledFor');
  });
  it('Monthly rules send only their own fields', () => {
    const base = { allocation: 'RECURRING' as const, startAt: at(2026, 10, 6, 9), frequency: 'MONTHLY' as const };
    const day = buildTaskRequest(draft({ ...base, monthlyRule: 'DAY_OF_MONTH', monthlyDay: '15' })).recurrence!;
    expect(day).toMatchObject({ monthlyRule: 'DAY_OF_MONTH', monthlyDay: 15 });
    expect(day).not.toHaveProperty('monthlyOrdinal');
    const pattern = buildTaskRequest(draft({ ...base, monthlyRule: 'WEEKDAY_PATTERN', monthlyOrdinal: '2', monthlyWeekday: '4' })).recurrence!;
    expect(pattern).toMatchObject({ monthlyRule: 'WEEKDAY_PATTERN', monthlyOrdinal: 2, monthlyWeekday: 4 });
    expect(pattern).not.toHaveProperty('monthlyDay');
  });
  it('End conditions: a date becomes endAt at the start time of day, a count becomes occurrenceCount', () => {
    const base = { allocation: 'RECURRING' as const, startAt: at(2026, 10, 6, 9, 15) };
    const onDate = buildTaskRequest(draft({ ...base, endCondition: 'ON_DATE', endDate: at(2026, 11, 1, 0) })).recurrence!;
    expect(onDate.endAt).toMatch(/^2026-11-01T09:15:00[+-]\d{2}:\d{2}$/);
    const count = buildTaskRequest(draft({ ...base, endCondition: 'AFTER_OCCURRENCES', occurrenceCount: '4' })).recurrence!;
    expect(count.occurrenceCount).toBe(4);
    expect(count).not.toHaveProperty('endAt');
  });
  it('clamps a blank or zero interval to 1, like web', () => {
    for (const interval of ['', '0', 'x']) {
      expect(buildTaskRequest(draft({ allocation: 'RECURRING', startAt: at(2026, 10, 6, 9), interval })).recurrence?.interval).toBe(1);
    }
  });
});
