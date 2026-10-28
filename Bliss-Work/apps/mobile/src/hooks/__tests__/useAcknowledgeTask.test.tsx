import { Alert } from 'react-native';
import { act, create } from 'react-test-renderer';
import { notifyManager, QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { StickyTaskDTO } from '@taskboard/shared';
import { qk } from '../queryKeys';
import { asAcknowledged, useAcknowledgeTask, useIgnoreTask } from '../useTasks';

// react-query batches its notifications onto a timer; deliver them inside the test's act() instead.
notifyManager.setScheduler((cb) => cb());

const mockTaskAction = jest.fn();
jest.mock('@taskboard/app/lib/runtime', () => ({ useRuntime: () => ({ api: { taskAction: (...a: unknown[]) => mockTaskAction(...a) } }) }));
jest.mock('@taskboard/app/store/session', () => ({ useSession: (sel: (s: unknown) => unknown) => sel({ user: { id: 'bob' } }) }));

const TASK = '00000000-0000-4000-8000-000000000001';
const OTHER = '00000000-0000-4000-8000-000000000002';
const task = (taskId: string, over: Partial<StickyTaskDTO> = {}): StickyTaskDTO => ({
  taskId, orgId: 'o', title: 'Review', description: '', senderId: 'alice', senderUsername: 'alice', myStatus: 'SENT',
  actions: ['ACKNOWLEDGE', 'IGNORE'], statusVersion: 3, assignedAt: '2026-10-05T10:00:00Z', acknowledgedAt: null,
  reassignCount: 1, reassignedAt: '2026-10-05T10:00:00Z',
  participants: [{ userId: 'bob', username: 'bob', status: 'SENT' }, { userId: 'carol', username: 'carol', status: 'SENT' }], ...over,
});

const mounted: ReturnType<typeof create>[] = [];
const clients: QueryClient[] = [];
function setup() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: Infinity }, mutations: { retry: false, gcTime: Infinity } } });
  clients.push(qc);
  qc.setQueryData(qk.tasksAssigned, [task(TASK), task(OTHER)]);
  qc.setQueryData(qk.taskDetail(TASK), task(TASK));
  let hook!: ReturnType<typeof useAcknowledgeTask>;
  let renderer!: ReturnType<typeof create>;
  function Probe() {
    hook = useAcknowledgeTask();
    return null;
  }
  act(() => {
    renderer = create(
      <QueryClientProvider client={qc}>
        <Probe />
      </QueryClientProvider>,
    );
  });
  mounted.push(renderer);
  const list = () => qc.getQueryData<StickyTaskDTO[]>(qk.tasksAssigned)!;
  const detail = () => qc.getQueryData<StickyTaskDTO>(qk.taskDetail(TASK))!;
  return { qc, list, detail, mutate: () => hook.mutateAsync({ taskId: TASK }), isPending: () => hook.isPending };
}

beforeEach(() => {
  mockTaskAction.mockReset();
  jest.spyOn(Alert, 'alert').mockImplementation(() => undefined);
});
afterEach(() => {
  act(() => mounted.splice(0).forEach((r) => r.unmount()));
  clients.splice(0).forEach((c) => c.clear()); // no timers left behind: Jest can exit
  jest.restoreAllMocks();
});

describe('asAcknowledged', () => {
  it('turns only MY still-new assignment of THAT task into an acknowledged one, as the server would answer', () => {
    const at = '2026-10-06T08:00:00.000Z';
    const out = asAcknowledged(task(TASK), TASK, at, 'bob');
    expect(out.myStatus).toBe('ACKNOWLEDGED');
    expect(out.acknowledgedAt).toBe(at);
    expect(out.actions).toEqual(['COMPLETE', 'LEAVE']);
    expect(out.participants.map((p) => [p.userId, p.status])).toEqual([['bob', 'ACKNOWLEDGED'], ['carol', 'SENT']]); // not carol's
  });
  it('leaves another task, and an assignment that is not new, alone', () => {
    const other = task(OTHER);
    expect(asAcknowledged(other, TASK, 'x', 'bob')).toBe(other);
    const done = task(TASK, { myStatus: 'COMPLETED', actions: [] });
    expect(asAcknowledged(done, TASK, 'x', 'bob')).toBe(done);
  });
});

describe('useAcknowledgeTask', () => {
  it('calls the server acknowledge for the task and nothing else (no user id from the client)', async () => {
    mockTaskAction.mockResolvedValue({ status: 'ACKNOWLEDGED', statusVersion: 4 });
    const h = setup();
    await act(async () => {
      await h.mutate();
    });
    expect(mockTaskAction).toHaveBeenCalledTimes(1);
    expect(mockTaskAction).toHaveBeenCalledWith(TASK, 'acknowledge');
  });

  it('shows the task as acknowledged BEFORE the server answers, then confirms with a success message only after it has', async () => {
    let resolve!: (v: unknown) => void;
    mockTaskAction.mockReturnValue(new Promise((r) => (resolve = r)));
    const h = setup();
    let pending!: Promise<unknown>;
    await act(async () => {
      pending = h.mutate();
    });

    expect(h.isPending()).toBe(true);
    expect(h.list()[0]!.myStatus).toBe('ACKNOWLEDGED');
    expect(h.detail().myStatus).toBe('ACKNOWLEDGED');
    expect(h.detail().acknowledgedAt).not.toBeNull();
    expect(h.list()[1]!.myStatus).toBe('SENT'); // another task untouched
    expect(Alert.alert).not.toHaveBeenCalled(); // not yet confirmed

    await act(async () => {
      resolve({ status: 'ACKNOWLEDGED', statusVersion: 4 });
      await pending;
    });
    expect(Alert.alert).toHaveBeenCalledTimes(1);
    expect((Alert.alert as jest.Mock).mock.calls[0]![0]).toBe('Acknowledged');
  });

  it('puts everything back exactly as it was and says why when the server refuses', async () => {
    mockTaskAction.mockRejectedValue(new Error('the task’s deadline has passed'));
    const h = setup();
    const before = JSON.stringify([h.list(), h.detail()]);
    await act(async () => {
      await h.mutate().catch(() => undefined);
    });
    // The refetch that follows is not wired in this test (no queryFn), so the cache is what the rollback left.
    expect(JSON.stringify([h.list(), h.detail()])).toBe(before);
    expect(h.list()[0]!.myStatus).toBe('SENT');
    expect(h.detail().actions).toContain('ACKNOWLEDGE');
    expect(Alert.alert).toHaveBeenCalledTimes(1);
    const [title, body] = (Alert.alert as jest.Mock).mock.calls[0]!;
    expect(title).toBe("Couldn't acknowledge");
    expect(body).toContain('deadline has passed');
    expect(body).toContain('try again');
  });

  it('allows a safe retry after a failure, which then succeeds', async () => {
    mockTaskAction.mockRejectedValueOnce(new Error('Network request failed')).mockResolvedValueOnce({ status: 'ACKNOWLEDGED', statusVersion: 4 });
    const h = setup();
    await act(async () => {
      await h.mutate().catch(() => undefined);
    });
    expect(h.list()[0]!.myStatus).toBe('SENT');

    await act(async () => {
      await h.mutate();
    });
    expect(mockTaskAction).toHaveBeenCalledTimes(2);
    expect(h.list()[0]!.myStatus).toBe('ACKNOWLEDGED');
    expect((Alert.alert as jest.Mock).mock.calls.map((c) => c[0])).toEqual(["Couldn't acknowledge", 'Acknowledged']);
  });

  it('marks the lists stale afterwards so what stays on screen is what the server holds', async () => {
    mockTaskAction.mockResolvedValue({ status: 'ACKNOWLEDGED', statusVersion: 4 });
    const h = setup();
    await act(async () => {
      await h.mutate();
    });
    expect(h.qc.getQueryState(qk.tasksAssigned)!.isInvalidated).toBe(true);
    expect(h.qc.getQueryState(qk.taskDetail(TASK))!.isInvalidated).toBe(true);
  });
});

describe('useIgnoreTask', () => {
  function setupIgnore() {
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: Infinity }, mutations: { retry: false, gcTime: Infinity } } });
    clients.push(qc);
    qc.setQueryData(qk.tasksAssigned, [task(TASK), task(OTHER)]);
    qc.setQueryData(qk.taskDetail(TASK), task(TASK));
    let hook!: ReturnType<typeof useIgnoreTask>;
    let renderer!: ReturnType<typeof create>;
    function Probe() {
      hook = useIgnoreTask();
      return null;
    }
    act(() => {
      renderer = create(
        <QueryClientProvider client={qc}>
          <Probe />
        </QueryClientProvider>,
      );
    });
    mounted.push(renderer);
    return { qc, mutate: () => hook.mutateAsync({ taskId: TASK }), list: () => qc.getQueryData<StickyTaskDTO[]>(qk.tasksAssigned)! };
  }

  it('calls the server ignore for the task and nothing else — never a delete, leave or complete', async () => {
    mockTaskAction.mockResolvedValue({ status: 'IGNORED', statusVersion: 4 });
    const h = setupIgnore();
    await act(async () => {
      await h.mutate();
    });
    expect(mockTaskAction).toHaveBeenCalledTimes(1);
    expect(mockTaskAction).toHaveBeenCalledWith(TASK, 'ignore');
  });

  it('does NOT remove or change the task on screen before the server has answered, then confirms only afterwards', async () => {
    let resolve!: (v: unknown) => void;
    mockTaskAction.mockReturnValue(new Promise((r) => (resolve = r)));
    const h = setupIgnore();
    let pending!: Promise<unknown>;
    await act(async () => {
      pending = h.mutate();
    });
    expect(h.list()).toHaveLength(2);
    expect(h.list()[0]!.myStatus).toBe('SENT'); // not optimistic: ignoring is not shown until it has happened
    expect(Alert.alert).not.toHaveBeenCalled();

    await act(async () => {
      resolve({ status: 'IGNORED', statusVersion: 4 });
      await pending;
    });
    expect((Alert.alert as jest.Mock).mock.calls[0]![0]).toBe('Task ignored');
    expect(h.qc.getQueryState(qk.tasksAssigned)!.isInvalidated).toBe(true);
    expect(h.qc.getQueryState(qk.taskDetail(TASK))!.isInvalidated).toBe(true);
  });

  it('on a refusal or a network error: nothing silently disappears, the reason is shown, and a retry works', async () => {
    mockTaskAction.mockRejectedValueOnce(new Error('Network request failed')).mockResolvedValueOnce({ status: 'IGNORED', statusVersion: 4 });
    const h = setupIgnore();
    await act(async () => {
      await h.mutate().catch(() => undefined);
    });
    expect(h.list()).toHaveLength(2);
    expect(h.list()[0]!.myStatus).toBe('SENT');
    const [title, body] = (Alert.alert as jest.Mock).mock.calls[0]!;
    expect(title).toBe("Couldn't ignore this task");
    expect(body).toContain('Network request failed');
    expect(body).toContain('try again');

    await act(async () => {
      await h.mutate();
    });
    expect(mockTaskAction).toHaveBeenCalledTimes(2);
    expect((Alert.alert as jest.Mock).mock.calls.map((c) => c[0])).toEqual(["Couldn't ignore this task", 'Task ignored']);
  });

  it('refreshes the lists even after a failure, since a refusal usually means the screen was stale', async () => {
    mockTaskAction.mockRejectedValue(new Error('cannot ignore from ACKNOWLEDGED'));
    const h = setupIgnore();
    await act(async () => {
      await h.mutate().catch(() => undefined);
    });
    expect(h.qc.getQueryState(qk.tasksAssigned)!.isInvalidated).toBe(true);
    expect(h.qc.getQueryState(qk.taskDetail(TASK))!.isInvalidated).toBe(true);
  });
});
