import type { AssigneeStatus, ScheduledTaskDTO, SentTaskDTO, StickyTaskDTO, TaskAction } from '@taskboard/shared';
import {
  buildTaskRows,
  describeRecurrence,
  filterPeopleByMode,
  filterTaskRows,
  matchesQuery,
  peopleOf,
  PRIMARY_ROLE_KEYS,
  reassignState,
  rollupStatus,
  roleActions,
  roleButtons,
  inlineActions,
  type RoleButton,
  type RoleKey,
  type TaskRow,
  sortSchedules,
  taskDate,
  tasksByDay,
  windowRows,
} from '../taskFeed';
import { dayKey } from '../meetings';

const ME = 'me-0000';
const id = (n: number) => `00000000-0000-4000-8000-${String(n).padStart(12, '0')}`;

function assigned(n: number, over: Partial<StickyTaskDTO> = {}): StickyTaskDTO {
  return {
    taskId: id(n), orgId: 'o', title: `Assigned ${n}`, description: `desc ${n}`, senderId: id(900 + n), senderUsername: `sender${n}`,
    senderDisplayName: `Sender ${n}`, myStatus: 'SENT', actions: ['ACKNOWLEDGE', 'IGNORE'], statusVersion: 1,
    assignedAt: `2026-10-0${n}T10:00:00Z`, acknowledgedAt: null, participants: [], ...over,
  };
}
function sent(n: number, statuses: AssigneeStatus[] = ['SENT'], over: Partial<SentTaskDTO> = {}): SentTaskDTO {
  return {
    taskId: id(n), title: `Sent ${n}`, description: `sent desc ${n}`, createdAt: `2026-10-0${n}T12:00:00Z`, participants: [],
    assignees: statuses.map((status, i) => ({ assigneeId: id(500 + i), assigneeUsername: `person${i}`, status })),
    ...over,
  };
}
const names = (rows: { title: string }[]) => rows.map((r) => r.title);
const filter = (over: Partial<Parameters<typeof filterTaskRows>[1]> = {}) => ({ tab: 'all' as const, status: null, person: null, query: '', ...over });

describe('buildTaskRows', () => {
  it('merges both lists into one list, newest first', () => {
    const rows = buildTaskRows([assigned(1), assigned(4)], [sent(2), sent(5)], ME);
    expect(names(rows)).toEqual(['Sent 5', 'Assigned 4', 'Sent 2', 'Assigned 1']);
  });
  it('shows a task I sent to myself ONCE, keeping my assigned view (it has the actions) and the creator side', () => {
    const rows = buildTaskRows([assigned(3, { taskId: id(77), actions: ['COMPLETE', 'LEAVE'], myStatus: 'ACKNOWLEDGED' })], [sent(3, ['ACKNOWLEDGED'], { taskId: id(77) })], ME);
    expect(rows).toHaveLength(1);
    expect(rows[0]!.assigned).toBeDefined();
    expect(rows[0]!.sent).toBeDefined();
    expect(rows[0]!.creatorName).toBe('You');
    expect(rows[0]!.actions).toEqual(['COMPLETE', 'LEAVE']);
  });
  it('names a creator and the people on a task, resolving real names when it can', () => {
    const t = assigned(1, { participants: [{ userId: ME, username: 'me', status: 'SENT' }, { userId: id(20), username: 'priya.k', status: 'ACKNOWLEDGED' }] });
    const row = buildTaskRows([t], [], ME, (uid, fb) => (uid === id(20) ? 'Priya K' : fb))[0]!;
    expect(row.creatorName).toBe('Sender 1');
    expect(row.people).toEqual([{ id: id(20), name: 'Priya K' }]); // never lists me
  });
  it('gives a task I sent a progress count and a single rolled-up status', () => {
    const row = buildTaskRows([], [sent(1, ['COMPLETED', 'ACKNOWLEDGED', 'COMPLETED'])], ME)[0]!;
    expect(row.progress).toEqual({ done: 2, total: 3 });
    expect(row.status).toBe('ACKNOWLEDGED');
    expect(row.actions).toEqual([]);
  });
  it('sorts a task with an unreadable timestamp last, and never repeats a task id', () => {
    const rows = buildTaskRows([assigned(2, { assignedAt: 'nope' }), assigned(1), assigned(1)], [], ME);
    expect(names(rows)).toEqual(['Assigned 1', 'Assigned 2']);
  });
  it('copes with nothing loaded', () => {
    expect(buildTaskRows(undefined, undefined, ME)).toEqual([]);
  });
});

describe('rollupStatus', () => {
  it('follows the documented rule', () => {
    expect(rollupStatus(['COMPLETED', 'COMPLETED'])).toBe('COMPLETED');
    expect(rollupStatus(['COMPLETED', 'SENT'])).toBe('SENT');
    expect(rollupStatus(['ACKNOWLEDGED', 'COMPLETED'])).toBe('ACKNOWLEDGED');
    expect(rollupStatus(['COMPLETED', 'MISSED', 'LEFT'])).toBe('MISSED');
    expect(rollupStatus(['COMPLETED', 'LEFT', 'IGNORED'])).toBe('LEFT');
    expect(rollupStatus(['IGNORED'])).toBe('IGNORED');
    expect(rollupStatus([])).toBe('SENT');
  });
});

describe('tabs', () => {
  const rows = buildTaskRows([assigned(1), assigned(2, { taskId: id(77) })], [sent(3), sent(4, ['SENT'], { taskId: id(77) })], ME);
  it('All is everything I am involved in; My Tasks only what I created; Assigned to Me only what was sent to me', () => {
    expect(names(filterTaskRows(rows, filter({ tab: 'all' })))).toHaveLength(3);
    expect(names(filterTaskRows(rows, filter({ tab: 'mine' })))).toEqual(['Sent 3', 'Assigned 2']);
    expect(names(filterTaskRows(rows, filter({ tab: 'assigned' })))).toEqual(['Assigned 2', 'Assigned 1']);
  });
});

describe('status filters', () => {
  const rows = buildTaskRows(
    [assigned(1, { myStatus: 'COMPLETED', actions: [] }), assigned(2, { myStatus: 'MISSED', actions: [] }), assigned(3, { myStatus: 'LEFT', actions: [] })],
    [sent(4, ['COMPLETED', 'SENT']), sent(5, ['IGNORED'])],
    ME,
  );
  it('Assigned to Me filters on MY status', () => {
    expect(names(filterTaskRows(rows, filter({ tab: 'assigned', status: 'MISSED' })))).toEqual(['Assigned 2']);
    expect(names(filterTaskRows(rows, filter({ tab: 'assigned', status: 'LEFT' })))).toEqual(['Assigned 3']);
  });
  it('My Tasks filters on ANY assignee’s status', () => {
    expect(names(filterTaskRows(rows, filter({ tab: 'mine', status: 'COMPLETED' })))).toEqual(['Sent 4']);
    expect(names(filterTaskRows(rows, filter({ tab: 'mine', status: 'IGNORED' })))).toEqual(['Sent 5']);
  });
  it('All looks at both sides', () => {
    expect(names(filterTaskRows(rows, filter({ status: 'COMPLETED' })))).toEqual(['Sent 4', 'Assigned 1']);
  });
  it('no filter keeps everything', () => {
    expect(filterTaskRows(rows, filter())).toHaveLength(5);
  });
});

describe('search', () => {
  const t = assigned(1, { title: 'Quarterly Access Review', description: 'Check the shared drive', participants: [{ userId: id(20), username: 'priya.k', status: 'SENT' }] });
  const rows = buildTaskRows([t, assigned(2)], [sent(3, ['SENT'], { title: 'Onboard analyst', description: 'laptop and badge' })], ME, (uid, fb) => (uid === id(20) ? 'Priya Kapoor' : fb));
  it('matches title, description, creator and the people on the task, case-insensitively', () => {
    expect(names(filterTaskRows(rows, filter({ query: 'ACCESS' })))).toEqual(['Quarterly Access Review']);
    expect(names(filterTaskRows(rows, filter({ query: 'shared drive' })))).toEqual(['Quarterly Access Review']);
    expect(names(filterTaskRows(rows, filter({ query: 'sender 2' })))).toEqual(['Assigned 2']);
    expect(names(filterTaskRows(rows, filter({ query: 'kapoor' })))).toEqual(['Quarterly Access Review']);
    expect(names(filterTaskRows(rows, filter({ query: 'person0' })))).toEqual(['Onboard analyst']);
  });
  it('needs every word to match somewhere, and an empty query matches all', () => {
    expect(names(filterTaskRows(rows, filter({ query: 'review kapoor' })))).toEqual(['Quarterly Access Review']);
    expect(filterTaskRows(rows, filter({ query: 'review zzz' }))).toEqual([]);
    expect(matchesQuery(rows[0]!, '   ')).toBe(true);
  });
});

describe('people filter', () => {
  const rows = buildTaskRows(
    [assigned(1, { participants: [{ userId: id(20), username: 'priya', status: 'SENT' }] })],
    [sent(2, ['SENT', 'COMPLETED']), sent(3, ['SENT'])],
    ME,
  );
  it('lists the people on the tab’s tasks, most frequent first, never me', () => {
    const ppl = peopleOf(rows, 'mine', ME);
    expect(ppl[0]).toEqual({ id: id(500), name: 'person0' }); // on both sent tasks
    expect(ppl.map((p) => p.id)).not.toContain(ME);
  });
  it('filters tasks to those involving the chosen person (as creator or participant)', () => {
    expect(names(filterTaskRows(rows, filter({ person: { id: id(501), name: 'person1' } })))).toEqual(['Sent 2']);
    expect(names(filterTaskRows(rows, filter({ person: { id: id(901), name: 'Sender 1' } })))).toEqual(['Assigned 1']);
  });
});

describe('windowing (pagination)', () => {
  it('returns only the first N, whatever is loaded', () => {
    const list = Array.from({ length: 50 }, (_, i) => i);
    expect(windowRows(list, 20)).toHaveLength(20);
    expect(windowRows(list, 200)).toHaveLength(50);
    expect(windowRows(list, 0)).toEqual([]);
    expect(windowRows(list, 20)[19]).toBe(19);
  });
});

describe('calendar', () => {
  const rows = buildTaskRows(
    [assigned(1, { deadlineAt: '2026-10-09T15:00:00Z' }), assigned(2)],
    [sent(3, ['SENT'], { deadlineAt: null })],
    ME,
  );
  it('puts a task on its deadline day when it has one, else the day it arrived', () => {
    expect(taskDate(rows.find((r) => r.title === 'Assigned 1')!).isDeadline).toBe(true);
    expect(taskDate(rows.find((r) => r.title === 'Assigned 2')!).isDeadline).toBe(false);
  });
  it('groups tasks by local day, in time order within a day', () => {
    const byDay = tasksByDay(rows);
    const day2 = byDay.get(dayKey(new Date('2026-10-02T10:00:00Z')));
    expect(day2?.map((r) => r.title)).toEqual(['Assigned 2']);
    expect(byDay.get(dayKey(new Date('2026-10-09T15:00:00Z')))?.map((r) => r.title)).toEqual(['Assigned 1']);
  });
  it('skips a task with no usable date', () => {
    expect(tasksByDay(buildTaskRows([assigned(1, { assignedAt: 'bad' })], [], ME)).size).toBe(0);
  });
});

describe('role-based actions', () => {
  const ALICE = 'alice-creator';
  const BOB = 'bob-assignee';
  const labels = (row: ReturnType<typeof buildTaskRows>[number], me: string) => roleButtons(roleActions(row, me)).map((b) => b.label);
  const asBob = (status: AssigneeStatus, actions: TaskAction[], over: Partial<StickyTaskDTO> = {}) =>
    buildTaskRows([assigned(1, { senderId: ALICE, myStatus: status, actions, participants: [{ userId: BOB, username: 'bob', status }], ...over })], [], BOB)[0]!;
  const asAlice = (statuses: AssigneeStatus[]) =>
    buildTaskRows([], [sent(1, statuses, { assignees: statuses.map((status, i) => ({ assigneeId: i === 0 ? BOB : `p${i}`, assigneeUsername: i === 0 ? 'bob' : `p${i}`, status })) })], ALICE)[0]!;

  describe('the ASSIGNEE', () => {
    it('sees Complete and Leave on a task in progress — and nothing else', () => {
      expect(labels(asBob('ACKNOWLEDGED', ['COMPLETE', 'LEAVE']), BOB)).toEqual(['Complete', 'Leave']);
    });
    it('sees Acknowledge and Ignore on a NEW task — and not Complete/Leave until it is acknowledged (the workflow web follows)', () => {
      const r = roleActions(asBob('SENT', ['ACKNOWLEDGE', 'IGNORE']), BOB);
      expect(roleButtons(r).map((b) => b.label)).toEqual(['Acknowledge', 'Ignore']);
      expect(r.acknowledge).toBe(true);
      expect(r.ignore).toBe(true);
      expect(r.complete).toBeUndefined();
      expect(r.leave).toBeUndefined();
    });
    it('sees Complete and Leave (no Acknowledge/Ignore) once the task is acknowledged', () => {
      const r = roleActions(asBob('ACKNOWLEDGED', ['COMPLETE', 'LEAVE']), BOB);
      expect(r.acknowledge).toBe(false);
      expect(r.ignore).toBe(false);
    });
    it('is offered exactly what the server allows: no Ignore if the server does not list it', () => {
      expect(labels(asBob('SENT', ['ACKNOWLEDGE']), BOB)).toEqual(['Acknowledge']);
      expect(labels(asBob('SENT', ['IGNORE']), BOB)).toEqual(['Ignore']);
    });
    it('runs exactly one call when the task is already acknowledged', () => {
      const r = roleActions(asBob('ACKNOWLEDGED', ['COMPLETE', 'LEAVE']), BOB);
      expect(r.complete).toEqual(['complete']);
      expect(r.leave).toEqual(['leave']);
    });
    it('never sees Withdraw or Write Review, whatever the status', () => {
      for (const st of ['SENT', 'ACKNOWLEDGED', 'COMPLETED', 'LEFT', 'IGNORED', 'MISSED'] as const) {
        const r = roleActions(asBob(st, st === 'SENT' ? ['ACKNOWLEDGE', 'IGNORE'] : st === 'ACKNOWLEDGED' ? ['COMPLETE', 'LEAVE'] : []), BOB);
        expect(r.withdraw).toEqual([]);
        expect(r.review).toEqual([]);
      }
    });
    it('has no buttons once the assignment is over (the server offers nothing)', () => {
      for (const st of ['COMPLETED', 'LEFT', 'IGNORED', 'MISSED'] as const) expect(labels(asBob(st, []), BOB)).toEqual([]);
    });
    it('only gets what the server allows: no Complete when the server offers no way to it', () => {
      expect(labels(asBob('ACKNOWLEDGED', ['LEAVE']), BOB)).toEqual(['Leave']);
    });
  });

  describe('the CREATOR', () => {
    it('sees Withdraw (an assignee is still open) and no Write Review before anyone has completed', () => {
      expect(labels(asAlice(['SENT']), ALICE)).toEqual(['Withdraw']);
      expect(labels(asAlice(['ACKNOWLEDGED', 'SENT']), ALICE)).toEqual(['Withdraw']);
    });
    it('sees Write Review once an assignee has completed, and Withdraw only while someone is still open', () => {
      expect(labels(asAlice(['COMPLETED', 'ACKNOWLEDGED']), ALICE)).toEqual(['Withdraw', 'Write Review']);
      expect(labels(asAlice(['COMPLETED']), ALICE)).toEqual(['Write Review', 'Reassign']); // completed as a whole: it can also be handed back
    });
    it('aims Withdraw only at open assignees and Write Review only at completed ones', () => {
      const r = roleActions(asAlice(['COMPLETED', 'ACKNOWLEDGED', 'LEFT']), ALICE);
      expect(r.withdraw.map((t) => t.status)).toEqual(['ACKNOWLEDGED']);
      expect(r.review.map((t) => t.status)).toEqual(['COMPLETED']);
    });
    it('has nothing to do when the assignees have all left, ignored or missed', () => {
      expect(labels(asAlice(['LEFT', 'IGNORED', 'MISSED']), ALICE)).toEqual([]);
    });
    it('never sees Complete or Leave', () => {
      for (const st of [['SENT'], ['ACKNOWLEDGED'], ['COMPLETED'], ['COMPLETED', 'SENT']] as AssigneeStatus[][]) {
        const r = roleActions(asAlice(st), ALICE);
        expect(r.complete).toBeUndefined();
        expect(r.leave).toBeUndefined();
      }
    });
    it('carries an existing review so it can be edited', () => {
      const row = buildTaskRows([], [sent(1, ['COMPLETED'], { assignees: [{ assigneeId: BOB, assigneeUsername: 'bob', status: 'COMPLETED', review: 'Great work', reviewRating: 4 }] })], ALICE)[0]!;
      expect(roleActions(row, ALICE).review[0]).toMatchObject({ id: BOB, review: 'Great work', reviewRating: 4 });
    });
    it('is recognised from the assigned side too (the sender is me), not only from my sent list', () => {
      const row = buildTaskRows([assigned(1, { senderId: ALICE, myStatus: 'COMPLETED', actions: [], participants: [{ userId: 'p9', username: 'p9', status: 'COMPLETED' }] })], [], ALICE)[0]!;
      expect(labels(row, ALICE)).toEqual(['Write Review', 'Reassign']);
    });
  });

  describe('identity comes from user ids, never names', () => {
    it('treats two different people called "Sam" as different people', () => {
      // Alice created it for a "Sam" (id p1); the viewer is ANOTHER "Sam" (id other-sam) who is not on the task at all.
      const row = buildTaskRows([], [sent(1, ['SENT'], { assignees: [{ assigneeId: 'p1', assigneeUsername: 'Sam', status: 'SENT' }] })], 'other-sam', (personId, fb) => (personId === 'p1' ? 'Sam' : fb))[0]!;
      // Whoever holds a sent-list row created it by definition — and the target is p1, never the viewer.
      expect(roleActions(row, 'other-sam').withdraw.map((t) => t.id)).toEqual(['p1']);
      expect(roleActions(row, 'other-sam').complete).toBeUndefined();
    });
    it('a sender whose name matches mine is still not me', () => {
      const row = buildTaskRows([assigned(1, { senderId: 'someone-else', senderDisplayName: 'Alice', actions: ['COMPLETE', 'LEAVE'], myStatus: 'ACKNOWLEDGED' })], [], ALICE)[0]!;
      expect(labels(row, ALICE)).toEqual(['Complete', 'Leave']); // an assignee: no Withdraw / Write Review
    });
  });

  describe('a task I assigned to MYSELF', () => {
    it('keeps Complete/Leave (the only way to finish my own part), and never lets me withdraw or review myself', () => {
      const me = 'solo';
      const t = assigned(1, { senderId: me, myStatus: 'ACKNOWLEDGED', actions: ['COMPLETE', 'LEAVE'], participants: [{ userId: me, username: 'me', status: 'ACKNOWLEDGED' }] });
      const row = buildTaskRows([t], [sent(1, ['ACKNOWLEDGED'], { taskId: t.taskId, assignees: [{ assigneeId: me, assigneeUsername: 'me', status: 'ACKNOWLEDGED' }] })], me)[0]!;
      expect(labels(row, me)).toEqual(['Complete', 'Leave']);
    });
  });
});

describe('schedules', () => {
  const sched = (n: number, nextRunAt: string): ScheduledTaskDTO => ({
    scheduleId: id(n), title: `S${n}`, description: '', channelIds: [], kind: 'SCHEDULED', startAt: nextRunAt, nextRunAt, weekdays: [],
    endCondition: 'NO_END', occurrenceCount: 0, assignees: [],
  });
  it('lists the one that runs next first', () => {
    expect(sortSchedules([sched(1, '2026-12-01T00:00:00Z'), sched(2, '2026-11-01T00:00:00Z'), sched(3, 'bad')]).map((s) => s.title)).toEqual(['S2', 'S1', 'S3']);
  });
});

describe('describeRecurrence', () => {
  it('describes recurring schedules in words', () => {
    expect(describeRecurrence({ kind: 'RECURRING', frequency: 'DAILY', interval: 1 })).toBe('Repeats daily');
    expect(describeRecurrence({ kind: 'RECURRING', frequency: 'WEEKLY', interval: 2 })).toBe('Repeats every 2 weeks');
    expect(describeRecurrence({ kind: 'RECURRING', frequency: 'MONTHLY', interval: null })).toBe('Repeats monthly');
  });
  it('says nothing for a one-off or an unknown frequency', () => {
    expect(describeRecurrence({ kind: 'SCHEDULED', frequency: null, interval: null })).toBeNull();
    expect(describeRecurrence({ kind: 'RECURRING', frequency: 'HOURLY', interval: 1 })).toBeNull();
  });
});

describe('filterPeopleByMode', () => {
  const users = [{ id: 'a' }, { id: 'b' }, { id: 'c' }];
  const convos = [{ peerId: 'a', unread: 0 }, { peerId: 'c', unread: 3 }];
  it('All is everyone; Direct is people I talk to; Unread is people with unread messages', () => {
    expect(filterPeopleByMode(users, 'all', convos).map((u) => u.id)).toEqual(['a', 'b', 'c']);
    expect(filterPeopleByMode(users, 'direct', convos).map((u) => u.id)).toEqual(['a', 'c']);
    expect(filterPeopleByMode(users, 'unread', convos).map((u) => u.id)).toEqual(['c']);
  });
  it('shows nobody for Direct/Unread until the conversations have loaded', () => {
    expect(filterPeopleByMode(users, 'direct', undefined)).toEqual([]);
    expect(filterPeopleByMode(users, 'unread', undefined)).toEqual([]);
    expect(filterPeopleByMode(users, 'all', undefined)).toHaveLength(3);
  });
});

describe('Add people — only while the task still has an open assignment', () => {
  const ALICE = 'alice-creator';
  const asCreator = (statuses: AssigneeStatus[]) =>
    buildTaskRows([], [sent(1, statuses, { assignees: statuses.map((status, i) => ({ assigneeId: `p${i}`, assigneeUsername: `p${i}`, status })) })], ALICE)[0]!;
  it('is offered to the creator of a new or acknowledged task', () => {
    expect(roleActions(asCreator(['SENT']), ALICE).canAdd).toBe(true);
    expect(roleActions(asCreator(['ACKNOWLEDGED']), ALICE).canAdd).toBe(true);
    expect(roleActions(asCreator(['COMPLETED', 'ACKNOWLEDGED']), ALICE).canAdd).toBe(true); // someone is still on it
  });
  it('is hidden once the task is completed — and when it is over any other way', () => {
    expect(roleActions(asCreator(['COMPLETED']), ALICE).canAdd).toBe(false);
    expect(roleActions(asCreator(['COMPLETED', 'COMPLETED']), ALICE).canAdd).toBe(false);
    for (const st of ['LEFT', 'IGNORED', 'MISSED'] as const) expect(roleActions(asCreator([st]), ALICE).canAdd).toBe(false);
  });
  it('is never offered to someone who did not create the task', () => {
    const asBob = buildTaskRows([assigned(1, { senderId: ALICE, myStatus: 'ACKNOWLEDGED', actions: ['COMPLETE', 'LEAVE'] })], [], 'bob')[0]!;
    expect(roleActions(asBob, 'bob').canAdd).toBe(false);
  });
  it('is recognised for a task I assigned to myself, while it is open', () => {
    const open = buildTaskRows([assigned(1, { senderId: 'solo', myStatus: 'ACKNOWLEDGED', actions: ['COMPLETE', 'LEAVE'], participants: [{ userId: 'solo', username: 'me', status: 'ACKNOWLEDGED' }] })], [], 'solo')[0]!;
    const done = buildTaskRows([assigned(1, { senderId: 'solo', myStatus: 'COMPLETED', actions: [], participants: [{ userId: 'solo', username: 'me', status: 'COMPLETED' }] })], [], 'solo')[0]!;
    expect(roleActions(open, 'solo').canAdd).toBe(true);
    expect(roleActions(done, 'solo').canAdd).toBe(false);
  });
});

describe('Reassign — the creator of a task that is completed as a whole', () => {
  const ALICE = 'alice-creator';
  const asCreator = (statuses: AssigneeStatus[]) =>
    buildTaskRows([], [sent(1, statuses, { assignees: statuses.map((status, i) => ({ assigneeId: `p${i}`, assigneeUsername: `p${i}`, status })) })], ALICE)[0]!;
  const keys = (row: TaskRow, me: string) => roleButtons(roleActions(row, me)).map((b) => b.key);

  it('is offered once somebody completed it and nobody is still on it (web isCompletedTask)', () => {
    expect(roleActions(asCreator(['COMPLETED']), ALICE).reassign).toBe(true);
    expect(roleActions(asCreator(['COMPLETED', 'COMPLETED']), ALICE).reassign).toBe(true);
    for (const st of ['LEFT', 'IGNORED', 'MISSED'] as const) expect(roleActions(asCreator(['COMPLETED', st]), ALICE).reassign).toBe(true);
    expect(keys(asCreator(['COMPLETED']), ALICE)).toEqual(['review', 'reassign']);
  });
  it('is hidden while anyone is still on the task, or when nobody completed it', () => {
    expect(roleActions(asCreator(['COMPLETED', 'SENT']), ALICE).reassign).toBe(false);
    expect(roleActions(asCreator(['COMPLETED', 'ACKNOWLEDGED']), ALICE).reassign).toBe(false);
    expect(roleActions(asCreator(['SENT']), ALICE).reassign).toBe(false);
    for (const st of ['LEFT', 'IGNORED', 'MISSED'] as const) expect(roleActions(asCreator([st]), ALICE).reassign).toBe(false);
    expect(keys(asCreator(['SENT']), ALICE)).toEqual(['withdraw']);
  });
  it('never appears for the assignee, however finished the task is — creator is decided by id, not by name', () => {
    const t = assigned(1, { senderId: ALICE, myStatus: 'COMPLETED', actions: [], participants: [{ userId: 'bob', username: 'alice-creator', status: 'COMPLETED' }] });
    const asBob = buildTaskRows([t], [], 'bob')[0]!;
    expect(roleActions(asBob, 'bob').reassign).toBe(false);
    expect(keys(asBob, 'bob')).toEqual([]);
    // The same task for its creator (a different id) does offer it.
    const asAlice = buildTaskRows([t], [], ALICE)[0]!;
    expect(roleActions(asAlice, ALICE).reassign).toBe(true);
  });
  it('is recognised for a task I assigned to myself, once I completed it', () => {
    const done = buildTaskRows([assigned(1, { senderId: 'solo', myStatus: 'COMPLETED', actions: [], participants: [{ userId: 'solo', username: 'me', status: 'COMPLETED' }] })], [], 'solo')[0]!;
    expect(roleActions(done, 'solo').reassign).toBe(true);
  });
  it('never appears together with Add people, and the two never overlap', () => {
    for (const statuses of [['COMPLETED'], ['SENT'], ['COMPLETED', 'ACKNOWLEDGED'], ['LEFT']] as AssigneeStatus[][]) {
      const r = roleActions(asCreator(statuses), ALICE);
      expect(r.reassign && r.canAdd).toBe(false);
    }
  });
});

describe('inlineActions — at most two rows of buttons on a card', () => {
  const b = (key: RoleKey): RoleButton => ({ key, label: key });
  it('keeps the first four and leaves the rest to the ⋮ sheet', () => {
    expect(inlineActions([b('complete'), b('leave'), b('withdraw'), b('review'), b('reassign')]).map((x) => x.key)).toEqual(['complete', 'leave', 'withdraw', 'review']);
    expect(inlineActions([b('review'), b('reassign')])).toHaveLength(2);
    expect(inlineActions([])).toEqual([]);
  });
});

describe('reassignment acknowledgement', () => {
  const ALICE = 'alice-creator';
  const BOB = 'bob-assignee';
  const REASSIGNED = { reassignCount: 1, reassignedAt: '2026-10-03T09:00:00Z' };
  const pending = (over: Partial<StickyTaskDTO> = {}) =>
    assigned(1, { senderId: ALICE, myStatus: 'SENT', actions: ['ACKNOWLEDGE', 'IGNORE'], participants: [{ userId: BOB, username: 'bob', status: 'SENT' }], ...REASSIGNED, ...over });
  const acked = (over: Partial<StickyTaskDTO> = {}) =>
    assigned(1, { senderId: ALICE, myStatus: 'ACKNOWLEDGED', actions: ['COMPLETE', 'LEAVE'], acknowledgedAt: '2026-10-03T09:30:00Z', participants: [{ userId: BOB, username: 'bob', status: 'ACKNOWLEDGED' }], ...REASSIGNED, ...over });
  const labelsOf = (t: StickyTaskDTO, me = BOB) => roleButtons(roleActions(buildTaskRows([t], [], me)[0]!, me)).map((b) => b.label);

  describe('reassignState', () => {
    it('is null for a task that was never reassigned, whatever its status — including a server too old to send the count', () => {
      expect(reassignState(assigned(1))).toBeNull();
      expect(reassignState(assigned(1, { reassignCount: 0 }))).toBeNull();
      expect(reassignState(acked({ reassignCount: undefined, reassignedAt: undefined }))).toBeNull();
      expect(reassignState(undefined)).toBeNull();
    });
    it('is pending while a reassigned task is still waiting for me', () => {
      expect(reassignState(pending())).toBe('pending');
    });
    it('is acknowledged once I have acknowledged it, and stays so after I complete it', () => {
      expect(reassignState(acked())).toBe('acknowledged');
      expect(reassignState(acked({ myStatus: 'COMPLETED', actions: [], completedAt: '2026-10-03T10:00:00Z' }))).toBe('acknowledged');
    });
    it('is null for a reassigned task I have since left or that was missed (nothing to acknowledge, nothing to claim)', () => {
      expect(reassignState(acked({ myStatus: 'LEFT', actions: [] }))).toBeNull();
      expect(reassignState(pending({ myStatus: 'MISSED', actions: [] }))).toBeNull();
    });
    it('treats a reassignment again as pending: the server cleared the earlier acknowledgement', () => {
      expect(reassignState(pending({ reassignCount: 2, acknowledgedAt: null }))).toBe('pending');
    });
  });

  describe('Acknowledge and Ignore after a reassignment', () => {
    it('are offered to the assignee of a reassigned, unacknowledged task — before anything else', () => {
      expect(labelsOf(pending())).toEqual(['Acknowledge', 'Ignore']);
      const r = roleActions(buildTaskRows([pending()], [], BOB)[0]!, BOB);
      expect(r.acknowledge).toBe(true);
      expect(r.ignore).toBe(true);
    });
    it('are offered even when the server is too old to send reassignCount: the buttons follow the server’s allowed actions, not that field', () => {
      expect(labelsOf(pending({ reassignCount: undefined, reassignedAt: undefined }))).toEqual(['Acknowledge', 'Ignore']);
    });
    it('are offered the same way for a task that was just assigned and never reassigned', () => {
      expect(labelsOf(assigned(1, { senderId: ALICE, participants: [{ userId: BOB, username: 'bob', status: 'SENT' }] }))).toEqual(['Acknowledge', 'Ignore']);
    });
    it('give way to Complete and Leave once acknowledged', () => {
      expect(labelsOf(acked())).toEqual(['Complete', 'Leave']);
    });
    it('are not offered when the server does not allow them (finished, ignored, left, missed — or withdrawn)', () => {
      expect(labelsOf(pending({ actions: [] }))).toEqual([]);
      for (const st of ['COMPLETED', 'IGNORED', 'LEFT', 'MISSED'] as const) expect(labelsOf(pending({ myStatus: st, actions: [] }))).toEqual([]);
    });
    it('a second reassignment is just another SENT assignment: the buttons are offered again, none left over from the first', () => {
      expect(labelsOf(pending({ reassignCount: 2, acknowledgedAt: null }))).toEqual(['Acknowledge', 'Ignore']);
    });
    it('never go to the creator, who is not the assignee, nor on a task I only created', () => {
      const asCreator = buildTaskRows([], [sent(1, ['SENT'])], ALICE)[0]!;
      const r = roleActions(asCreator, ALICE);
      expect(r.acknowledge).toBe(false);
      expect(r.ignore).toBe(false);
      expect(roleButtons(r).map((b) => b.key)).not.toContain('acknowledge');
      expect(roleButtons(r).map((b) => b.key)).not.toContain('ignore');
    });
    it('only the CURRENT assignee has them: someone else on the same task, whose own status the server says is not SENT, has none', () => {
      const other = assigned(1, { senderId: ALICE, myStatus: 'LEFT', actions: [], participants: [{ userId: BOB, username: 'bob', status: 'LEFT' }] });
      expect(labelsOf(other)).toEqual([]);
    });
    it('Acknowledge is the filled primary button, like Complete; Ignore is the outlined one', () => {
      expect(PRIMARY_ROLE_KEYS.has('acknowledge')).toBe(true);
      expect(PRIMARY_ROLE_KEYS.has('ignore')).toBe(false);
    });
    it('both fit inside the inline limit', () => {
      const r = roleButtons(roleActions(buildTaskRows([pending()], [], BOB)[0]!, BOB));
      expect(inlineActions(r).map((b) => b.key)).toEqual(['acknowledge', 'ignore']);
    });
  });
});
