import { act, create } from 'react-test-renderer';
import type { SentTaskDTO } from '@taskboard/shared';
import { buildTaskRows, roleActions, roleButtons } from '../../../lib/taskFeed';
import { TaskActionsSheet } from '../TaskActionsSheet';

jest.mock('lucide-react-native', () => new Proxy({}, { get: () => () => null }));
jest.mock('../../../theme/ThemeProvider', () => {
  const colors = require('../../../theme/themes').paletteFor('dominant', 'dark');
  return { useThemeColors: () => colors, useAppTheme: () => ({ colors, isDark: true }) };
});
// The glass popup needs the app's providers; what it SHOWS is under test.
jest.mock('../../../components/Modal', () => ({ Modal: ({ visible, children }: { visible: boolean; children: unknown }) => (visible ? children : null) }));

const ME = 'alice-creator';
const sent = (statuses: SentTaskDTO['assignees'][number]['status'][]): SentTaskDTO => ({
  taskId: '00000000-0000-4000-8000-000000000001', title: 'Quarterly review', description: '', createdAt: '2026-10-05T10:00:00Z', participants: [],
  assignees: statuses.map((status, i) => ({ assigneeId: `p${i}`, assigneeUsername: `p${i}`, status })),
});

function render(statuses: Parameters<typeof sent>[0], onButton: jest.Mock = jest.fn()) {
  const row = buildTaskRows([], [sent(statuses)], ME)[0]!;
  const roles = roleActions(row, ME);
  let r!: ReturnType<typeof create>;
  act(() => {
    r = create(<TaskActionsSheet row={row} buttons={roleButtons(roles)} canAdd={roles.canAdd} onClose={jest.fn()} onOpen={jest.fn()} onButton={onButton} onAddPeople={jest.fn()} />);
  });
  return r;
}
const labels = (r: ReturnType<typeof create>) => r.root.findAll((n) => n.props.accessibilityRole === 'button' && typeof n.props.accessibilityLabel === 'string').map((n) => n.props.accessibilityLabel as string);

describe('Quick Actions — Add people follows the task’s status', () => {
  it('is offered on a new / acknowledged task', () => {
    expect(labels(render(['SENT']))).toContain('Add people');
    expect(labels(render(['ACKNOWLEDGED']))).toContain('Add people');
  });
  it('is gone once the task is completed (and the other creator actions still show correctly)', () => {
    const l = labels(render(['COMPLETED']));
    expect(l).not.toContain('Add people');
    expect(l).toContain('Write Review'); // the completed task’s own action remains
    expect(l).not.toContain('Withdraw'); // nobody left to withdraw
  });
  it('leaves no placeholder behind: the tile is not rendered at all', () => {
    const done = render(['COMPLETED']);
    expect(done.root.findAll((n) => n.props.accessibilityLabel === 'Add people')).toHaveLength(0);
  });
});

describe('Quick Actions — Reassign follows the task’s status', () => {
  it('is offered to the creator of a completed task, beside Write Review', () => {
    expect(labels(render(['COMPLETED']))).toEqual(expect.arrayContaining(['Reassign', 'Write Review']));
  });
  it('is not offered while anyone is still on the task', () => {
    expect(labels(render(['SENT']))).not.toContain('Reassign');
    expect(labels(render(['COMPLETED', 'ACKNOWLEDGED']))).not.toContain('Reassign');
  });
  it('asks the caller to run the "reassign" action for that task', () => {
    const onButton = jest.fn();
    const r = render(['COMPLETED'], onButton);
    const tile = r.root.findAll((n) => n.props.accessibilityLabel === 'Reassign' && typeof n.props.onPress === 'function')[0]!;
    act(() => tile.props.onPress());
    expect(onButton).toHaveBeenCalledWith(expect.objectContaining({ taskId: '00000000-0000-4000-8000-000000000001' }), 'reassign');
  });
});

describe('Quick Actions — Acknowledge and Ignore for the assignee', () => {
  const asAssignee = (status: 'SENT' | 'ACKNOWLEDGED', onButton: jest.Mock = jest.fn()) => {
    const row = buildTaskRows([{ taskId: '00000000-0000-4000-8000-000000000001', orgId: 'o', title: 'Quarterly review', description: '', senderId: 'alice-creator', senderUsername: 'alice', senderDisplayName: 'Alice', myStatus: status, actions: status === 'SENT' ? ['ACKNOWLEDGE', 'IGNORE'] : ['COMPLETE', 'LEAVE'], statusVersion: 1, assignedAt: '2026-10-05T10:00:00Z', acknowledgedAt: null, participants: [], deadlineAt: null } as never], [], 'p0')[0]!;
    const roles = roleActions(row, 'p0');
    let r!: ReturnType<typeof create>;
    act(() => {
      r = create(<TaskActionsSheet row={row} buttons={roleButtons(roles)} canAdd={roles.canAdd} onClose={jest.fn()} onOpen={jest.fn()} onButton={onButton} onAddPeople={jest.fn()} />);
    });
    return r;
  };
  it('lists Acknowledge and Ignore tiles for a new task (and not Complete/Leave yet)', () => {
    const l = labels(asAssignee('SENT'));
    expect(l).toEqual(expect.arrayContaining(['Acknowledge', 'Ignore']));
    expect(l).not.toContain('Complete');
    expect(l).not.toContain('Leave');
  });
  it('lists Complete and Leave once acknowledged, with no Acknowledge/Ignore', () => {
    const l = labels(asAssignee('ACKNOWLEDGED'));
    expect(l).toEqual(expect.arrayContaining(['Complete', 'Leave']));
    expect(l).not.toContain('Acknowledge');
    expect(l).not.toContain('Ignore');
  });
  it('asks the caller to run "acknowledge" / "ignore" for that task', () => {
    const onButton = jest.fn();
    const r = asAssignee('SENT', onButton);
    for (const label of ['Acknowledge', 'Ignore']) {
      const tile = r.root.findAll((n) => n.props.accessibilityLabel === label && typeof n.props.onPress === 'function')[0]!;
      act(() => tile.props.onPress());
    }
    expect(onButton.mock.calls.map((c) => c[1])).toEqual(['acknowledge', 'ignore']);
  });
});
