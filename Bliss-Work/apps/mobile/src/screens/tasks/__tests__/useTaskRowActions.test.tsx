import { Alert } from 'react-native';
import { act, create } from 'react-test-renderer';
import type { SentTaskDTO } from '@taskboard/shared';
import { buildTaskRows, roleButtons, roleActions, type RoleKey, type TaskRow } from '../../../lib/taskFeed';
import { useTaskRowActions } from '../useTaskRowActions';

// The sheets are other components' business; this is about what `run` does.
jest.mock('../TaskActionsSheet', () => ({ TaskActionsSheet: () => null }));
jest.mock('../TaskTargetSheets', () => ({ AssigneePickerSheet: () => null, ReviewSheet: () => null }));
jest.mock('../../../components/MemberPickerSheet', () => ({ MemberPickerSheet: () => null }));

let mockMe: string | undefined = 'alice-creator';
jest.mock('@taskboard/app/store/session', () => ({ useSession: (sel: (s: unknown) => unknown) => sel({ user: mockMe ? { id: mockMe } : undefined }) }));
const mockReassign = jest.fn();
const mockAcknowledge = jest.fn();
const mockIgnore = jest.fn();
const mockSteps = jest.fn();
const mockMutation = () => ({ mutate: jest.fn(), isPending: false });
jest.mock('../../../hooks/useTasks', () => ({
  useTaskSteps: () => ({ mutate: mockSteps, isPending: false }),
  useWithdrawAssignee: () => mockMutation(),
  useReviewTask: () => mockMutation(),
  useAddTaskPeople: () => mockMutation(),
  useReassignTask: () => ({ mutate: mockReassign, isPending: false }),
  useAcknowledgeTask: () => ({ mutate: mockAcknowledge, isPending: false }),
  useIgnoreTask: () => ({ mutate: mockIgnore, isPending: false }),
}));

const TASK = '00000000-0000-4000-8000-000000000001';
const sent = (statuses: SentTaskDTO['assignees'][number]['status'][]): SentTaskDTO => ({
  taskId: TASK, title: 'Testing', description: '', createdAt: '2026-10-05T10:00:00Z', participants: [],
  assignees: statuses.map((status, i) => ({ assigneeId: `p${i}`, assigneeUsername: `p${i}`, status })),
});

function harness() {
  let api!: ReturnType<typeof useTaskRowActions>;
  function Probe() {
    api = useTaskRowActions({ navigate: jest.fn() } as never);
    return null;
  }
  act(() => {
    create(<Probe />);
  });
  return () => api;
}
const rowFor = (statuses: Parameters<typeof sent>[0], me: string): TaskRow => buildTaskRows([], [sent(statuses)], me)[0]!;

beforeEach(() => {
  mockMe = 'alice-creator';
  mockReassign.mockClear();
  mockAcknowledge.mockReset();
  mockIgnore.mockReset();
  mockSteps.mockReset();
  jest.spyOn(Alert, 'alert').mockImplementation(() => undefined);
});
afterEach(() => jest.restoreAllMocks());

describe('Reassign — what pressing it does', () => {
  it('asks first, and only then calls the real reassign mutation with the task id', () => {
    const get = harness();
    const row = rowFor(['COMPLETED'], 'alice-creator');
    act(() => get().run(row, 'reassign'));
    expect(Alert.alert).toHaveBeenCalledTimes(1);
    expect(mockReassign).not.toHaveBeenCalled(); // not before the confirmation

    const buttons = (Alert.alert as jest.Mock).mock.calls[0]![2] as { text: string; onPress?: () => void }[];
    expect(buttons.map((b) => b.text)).toEqual(['Cancel', 'Reassign']);
    act(() => buttons[1]!.onPress!());
    expect(mockReassign).toHaveBeenCalledTimes(1);
    expect(mockReassign.mock.calls[0]![0]).toEqual({ taskId: TASK });
  });
  it('Cancel does nothing', () => {
    const get = harness();
    act(() => get().run(rowFor(['COMPLETED'], 'alice-creator'), 'reassign'));
    const buttons = (Alert.alert as jest.Mock).mock.calls[0]![2] as { text: string; onPress?: () => void }[];
    expect(buttons[0]!.onPress).toBeUndefined();
    expect(mockReassign).not.toHaveBeenCalled();
  });
  it('does nothing at all for the assignee of the same completed task', () => {
    mockMe = 'p0'; // set BEFORE the hook renders: the hook reads the signed-in user
    const get = harness();
    const asAssignee = buildTaskRows([{ taskId: TASK, orgId: 'o', title: 'Testing', description: '', senderId: 'alice-creator', senderUsername: 'alice', senderDisplayName: 'Alice', myStatus: 'COMPLETED', actions: [], statusVersion: 1, assignedAt: '2026-10-05T10:00:00Z', acknowledgedAt: null, participants: [{ userId: 'p0', username: 'p0', status: 'COMPLETED' }], deadlineAt: null } as never], [], 'p0')[0]!;
    expect(get().buttonsFor(asAssignee).map((b) => b.key)).toEqual([]);
    act(() => get().run(asAssignee, 'reassign'));
    expect(Alert.alert).not.toHaveBeenCalled();
    expect(mockReassign).not.toHaveBeenCalled();
  });
  it('does nothing for the creator while someone is still on the task', () => {
    const get = harness();
    act(() => get().run(rowFor(['COMPLETED', 'ACKNOWLEDGED'], 'alice-creator'), 'reassign'));
    expect(Alert.alert).not.toHaveBeenCalled();
    expect(mockReassign).not.toHaveBeenCalled();
  });
  it('buttonsFor offers Reassign to the creator of a completed task only', () => {
    const get = harness();
    const keys = (statuses: Parameters<typeof sent>[0]) => get().buttonsFor(rowFor(statuses, 'alice-creator')).map((b) => b.key as RoleKey);
    expect(keys(['COMPLETED'])).toContain('reassign');
    expect(keys(['SENT'])).not.toContain('reassign');
    expect(roleButtons(roleActions(rowFor(['COMPLETED'], 'alice-creator'), 'someone-else')).map((b) => b.key)).toContain('reassign'); // a sent-list row IS the creator's by definition
  });
});

const assignee = (over: Record<string, unknown> = {}): TaskRow =>
  buildTaskRows([{ taskId: TASK, orgId: 'o', title: 'Testing', description: '', senderId: 'alice-creator', senderUsername: 'alice', senderDisplayName: 'Alice', myStatus: 'SENT', actions: ['ACKNOWLEDGE', 'IGNORE'], statusVersion: 3, assignedAt: '2026-10-05T10:00:00Z', acknowledgedAt: null, participants: [{ userId: 'p0', username: 'p0', status: 'SENT' }], deadlineAt: null, ...over } as never], [], 'p0')[0]!;
const reassigned = { reassignCount: 1, reassignedAt: '2026-10-05T10:00:00Z' };

describe('Acknowledge — what pressing it does', () => {
  it('sends one acknowledge for the task with no user id (the server decides who is asking)', () => {
    mockMe = 'p0';
    const get = harness();
    act(() => get().run(assignee(), 'acknowledge'));
    expect(mockAcknowledge).toHaveBeenCalledTimes(1);
    expect(mockAcknowledge.mock.calls[0]![0]).toEqual({ taskId: TASK });
    expect(Alert.alert).not.toHaveBeenCalled(); // it does not ask first: acknowledging is not destructive
  });
  it('works the same for a task that was reassigned to me', () => {
    mockMe = 'p0';
    const get = harness();
    act(() => get().run(assignee(reassigned), 'acknowledge'));
    expect(mockAcknowledge).toHaveBeenCalledTimes(1);
  });
  it('ignores a second tap while the first is still in flight, and allows a retry once it has settled', () => {
    mockMe = 'p0';
    const get = harness();
    const row = assignee();
    act(() => get().run(row, 'acknowledge'));
    act(() => get().run(row, 'acknowledge'));
    expect(mockAcknowledge).toHaveBeenCalledTimes(1);
    expect(get().busyFor(row)).toBe('acknowledge');

    act(() => mockAcknowledge.mock.calls[0]![1].onSettled()); // e.g. the request failed
    expect(get().busyFor(row)).toBeUndefined();
    act(() => get().run(row, 'acknowledge'));
    expect(mockAcknowledge).toHaveBeenCalledTimes(2);
  });
  it('does not let Ignore (or Complete/Leave) start while an acknowledgement is in flight', () => {
    mockMe = 'p0';
    const get = harness();
    const row = assignee();
    act(() => get().run(row, 'acknowledge'));
    act(() => get().run(row, 'ignore'));
    act(() => get().run(row, 'complete'));
    act(() => get().run(row, 'leave'));
    expect(Alert.alert).not.toHaveBeenCalled(); // Ignore would have asked
    expect(mockAcknowledge).toHaveBeenCalledTimes(1);
    expect(mockIgnore).not.toHaveBeenCalled();
    expect(mockSteps).not.toHaveBeenCalled();
  });
  it('does nothing once the task is already acknowledged', () => {
    mockMe = 'p0';
    const get = harness();
    act(() => get().run(assignee({ myStatus: 'ACKNOWLEDGED', actions: ['COMPLETE', 'LEAVE'], acknowledgedAt: '2026-10-05T11:00:00Z' }), 'acknowledge'));
    expect(mockAcknowledge).not.toHaveBeenCalled();
  });
  it('does nothing for the creator, who is not the assignee', () => {
    const get = harness(); // signed in as alice-creator
    act(() => get().run(rowFor(['SENT'], 'alice-creator'), 'acknowledge'));
    expect(mockAcknowledge).not.toHaveBeenCalled();
  });
  it('buttonsFor lists Acknowledge then Ignore for the assignee of a new OR a reassigned task', () => {
    mockMe = 'p0';
    const get = harness();
    expect(get().buttonsFor(assignee()).map((b) => b.key)).toEqual(['acknowledge', 'ignore']);
    expect(get().buttonsFor(assignee(reassigned)).map((b) => b.key)).toEqual(['acknowledge', 'ignore']);
  });
});

describe('Ignore — what pressing it does', () => {
  const confirmButtons = () => (Alert.alert as jest.Mock).mock.calls[0]![2] as { text: string; style?: string; onPress?: () => void }[];

  it('asks first (it declines the assignment), and only then calls the real ignore mutation with the task id', () => {
    mockMe = 'p0';
    const get = harness();
    act(() => get().run(assignee(), 'ignore'));
    expect(Alert.alert).toHaveBeenCalledTimes(1);
    expect((Alert.alert as jest.Mock).mock.calls[0]![0]).toBe('Ignore this task?');
    expect(mockIgnore).not.toHaveBeenCalled(); // not before the confirmation
    expect(confirmButtons().map((b) => b.text)).toEqual(['Cancel', 'Ignore']);
    expect(confirmButtons()[1]!.style).toBe('destructive');
    act(() => confirmButtons()[1]!.onPress!());
    expect(mockIgnore).toHaveBeenCalledTimes(1);
    expect(mockIgnore.mock.calls[0]![0]).toEqual({ taskId: TASK });
    // never the delete/leave/complete calls
    expect(mockSteps).not.toHaveBeenCalled();
  });
  it('Cancel does nothing, and the buttons stay available', () => {
    mockMe = 'p0';
    const get = harness();
    const row = assignee();
    act(() => get().run(row, 'ignore'));
    expect(confirmButtons()[0]!.onPress).toBeUndefined();
    expect(mockIgnore).not.toHaveBeenCalled();
    expect(get().busyFor(row)).toBeUndefined();
  });
  it('works for a task that was reassigned to me', () => {
    mockMe = 'p0';
    const get = harness();
    act(() => get().run(assignee(reassigned), 'ignore'));
    act(() => confirmButtons()[1]!.onPress!());
    expect(mockIgnore).toHaveBeenCalledTimes(1);
  });
  it('sends ONE ignore however many times it is confirmed or tapped while in flight, and allows a retry after a failure', () => {
    mockMe = 'p0';
    const get = harness();
    const row = assignee();
    act(() => get().run(row, 'ignore'));
    const confirm = confirmButtons()[1]!;
    act(() => confirm.onPress!());
    act(() => confirm.onPress!()); // a second confirm of the same dialog
    act(() => get().run(row, 'ignore')); // tapping Ignore again while it is under way: no second dialog
    act(() => get().run(row, 'acknowledge'));
    expect(Alert.alert).toHaveBeenCalledTimes(1);
    expect(mockIgnore).toHaveBeenCalledTimes(1);
    expect(mockAcknowledge).not.toHaveBeenCalled();
    expect(get().busyFor(row)).toBe('ignore');

    act(() => mockIgnore.mock.calls[0]![1].onSettled()); // the request failed (the hook shows the error)
    expect(get().busyFor(row)).toBeUndefined();
    act(() => get().run(row, 'ignore'));
    expect(Alert.alert).toHaveBeenCalledTimes(2);
  });
  it('is not offered once the task is acknowledged, finished, or to the creator', () => {
    mockMe = 'p0';
    const get = harness();
    act(() => get().run(assignee({ myStatus: 'ACKNOWLEDGED', actions: ['COMPLETE', 'LEAVE'] }), 'ignore'));
    act(() => get().run(assignee({ myStatus: 'COMPLETED', actions: [] }), 'ignore'));
    expect(Alert.alert).not.toHaveBeenCalled();
    mockMe = 'alice-creator';
    const asCreator = harness();
    act(() => asCreator().run(rowFor(['SENT'], 'alice-creator'), 'ignore'));
    expect(Alert.alert).not.toHaveBeenCalled();
    expect(mockIgnore).not.toHaveBeenCalled();
  });
});

describe('Complete and Leave once the task is acknowledged', () => {
  it('Complete is ONE call and is not offered before acknowledging (the task shows Acknowledge/Ignore instead)', () => {
    mockMe = 'p0';
    const get = harness();
    act(() => get().run(assignee({ myStatus: 'ACKNOWLEDGED', actions: ['COMPLETE', 'LEAVE'] }), 'complete'));
    expect(mockSteps.mock.calls[0]![0]).toEqual({ taskId: TASK, steps: ['complete'] });
    mockSteps.mockClear();
    act(() => get().run(assignee(), 'complete')); // still SENT
    expect(mockSteps).not.toHaveBeenCalled();
  });
});
