import { Alert } from 'react-native';
import { act, create } from 'react-test-renderer';
import { notifyManager, QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { ForwardRecipient } from '../../lib/forwardRecipients';
import { useForwardMessage } from '../useMessages';

notifyManager.setScheduler((cb) => cb());

const mockForward = jest.fn();
jest.mock('@taskboard/app/lib/runtime', () => ({ useRuntime: () => ({ api: { forwardMessages: (...a: unknown[]) => mockForward(...a) } }) }));

const person: ForwardRecipient = { kind: 'user', id: 'u1', name: 'Priya', subtitle: 'Member' };
const chan: ForwardRecipient = { kind: 'channel', id: 'c1', name: 'design', subtitle: '4 members' };
const chan2: ForwardRecipient = { kind: 'channel', id: 'c2', name: 'ops', subtitle: '4 members' };

const clients: QueryClient[] = [];
function setup() {
  const qc = new QueryClient({ defaultOptions: { mutations: { retry: false, gcTime: Infinity } } });
  clients.push(qc);
  let hook!: ReturnType<typeof useForwardMessage>;
  let r!: ReturnType<typeof create>;
  function Probe() {
    hook = useForwardMessage();
    return null;
  }
  act(() => {
    r = create(
      <QueryClientProvider client={qc}>
        <Probe />
      </QueryClientProvider>,
    );
  });
  return { run: (recipients: ForwardRecipient[]) => hook.mutateAsync({ messageId: 'msg-1', recipients }), unmount: () => act(() => r.unmount()) };
}

beforeEach(() => {
  mockForward.mockReset();
  jest.spyOn(Alert, 'alert').mockImplementation(() => undefined);
});
afterEach(() => {
  clients.splice(0).forEach((c) => c.clear());
  jest.restoreAllMocks();
});

describe('useForwardMessage', () => {
  it('forwards ONE message to members and channels in one request, as the existing batch API expects', async () => {
    mockForward.mockResolvedValue({
      results: [
        { targetKind: 'user', targetId: 'u1', ok: true, messageIds: ['x'] },
        { targetKind: 'channel', targetId: 'c1', ok: true, messageIds: ['y'] },
      ],
    });
    const h = setup();
    await act(async () => {
      await h.run([person, chan]);
    });
    expect(mockForward).toHaveBeenCalledTimes(1);
    expect(mockForward).toHaveBeenCalledWith({
      messageIds: ['msg-1'],
      targets: [{ kind: 'user', id: 'u1' }, { kind: 'channel', id: 'c1' }],
    });
    expect(Alert.alert).toHaveBeenCalledWith('Message forwarded to 2 recipients', undefined);
    h.unmount();
  });

  it('names the destinations that refused it, and how many got it', async () => {
    mockForward.mockResolvedValue({
      results: [
        { targetKind: 'user', targetId: 'u1', ok: true, messageIds: ['x'] },
        { targetKind: 'channel', targetId: 'c1', ok: false, error: 'forbidden', messageIds: [] },
        { targetKind: 'channel', targetId: 'c2', ok: false, error: 'internal', messageIds: [] },
      ],
    });
    const h = setup();
    await act(async () => {
      await h.run([person, chan, chan2]);
    });
    const [title, body] = (Alert.alert as jest.Mock).mock.calls[0]!;
    expect(title).toBe('Forwarded with errors');
    expect(body).toContain('Delivered to 1 of 3');
    expect(body).toContain("• design — you can't send there");
    expect(body).toContain("• ops — it couldn't be delivered");
    h.unmount();
  });

  it('tells the person when the request itself fails', async () => {
    mockForward.mockRejectedValue(new Error('Failed to fetch'));
    const h = setup();
    await act(async () => {
      await h.run([person]).catch(() => undefined);
    });
    expect((Alert.alert as jest.Mock).mock.calls[0]![0]).toBe("Couldn't forward message");
    h.unmount();
  });
});
