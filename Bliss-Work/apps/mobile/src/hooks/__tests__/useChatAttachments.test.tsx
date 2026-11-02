import { Alert } from 'react-native';
import { act, create } from 'react-test-renderer';
import { parseChatEnvelope } from '@taskboard/app/chatEnvelope';
import { UploadError } from '../../lib/uploadAttachment';
import { useChatAttachments } from '../useChatAttachments';

const mockUpload = jest.fn();
jest.mock('../../lib/uploadAttachment', () => {
  const actual = jest.requireActual('../../lib/uploadAttachment');
  return { ...actual, uploadAttachmentNative: (...a: unknown[]) => mockUpload(...a) };
});
const mockCommit = jest.fn(async () => undefined);
jest.mock('@taskboard/app/lib/runtime', () => ({
  useRuntime: () => ({ api: { commitAttachment: mockCommit }, config: { messagingBase: 'https://m', authBase: 'https://a', persistToken: jest.fn(), getRefreshToken: jest.fn() } }),
}));
jest.mock('@taskboard/app/lib/refresh', () => ({ refreshSession: jest.fn(async () => null) }));
jest.mock('@taskboard/app/store/session', () => ({ useSession: { getState: () => ({ accessToken: 'tok' }) } }));
const mockPickDoc = jest.fn();
const mockPickImage = jest.fn();
jest.mock('expo-document-picker', () => ({ getDocumentAsync: (...a: unknown[]) => mockPickDoc(...a) }));
jest.mock('expo-image-picker', () => ({ launchImageLibraryAsync: (...a: unknown[]) => mockPickImage(...a) }));

type Api = ReturnType<typeof useChatAttachments>;
const send = jest.fn();

function harness() {
  let api!: Api;
  function Probe() {
    api = useChatAttachments('scope-1', (body, replyToId) => send(body, replyToId), 'conversation');
    return null;
  }
  let r!: ReturnType<typeof create>;
  act(() => {
    r = create(<Probe />);
  });
  return { get: () => api, unmount: () => act(() => r.unmount()) };
}

const doc = (name: string, uri = `file:///cache/${name}`, size = 1000) => ({ uri, name, mimeType: name.endsWith('.png') ? 'image/png' : 'application/pdf', size });
const pickDocs = async (h: ReturnType<typeof harness>, ...assets: ReturnType<typeof doc>[]) => {
  mockPickDoc.mockResolvedValueOnce({ canceled: false, assets });
  await act(async () => {
    await h.get().pickFiles();
  });
};
const uploadedAs = (id: string, name: string, mime = 'application/pdf', sizeBytes = 1000) => ({ id, filename: name, mime, sizeBytes });
/** An upload that stays in flight until the test settles it; honours the abort signal like the real one. */
function deferredUpload() {
  const calls: { resolve: (v: unknown) => void; reject: (e: unknown) => void; params: any }[] = [];
  mockUpload.mockImplementation(
    (params: any) =>
      new Promise((resolve, reject) => {
        calls.push({ resolve, reject, params });
        params.signal?.addEventListener('abort', () => reject(new UploadError(0, 'upload cancelled', 'cancelled')), { once: true });
      }),
  );
  return calls;
}
const flush = () => act(async () => { await Promise.resolve(); });

beforeEach(() => {
  mockUpload.mockReset();
  mockPickDoc.mockReset();
  mockPickImage.mockReset();
  mockCommit.mockClear();
  send.mockReset();
  send.mockResolvedValue({ messageId: 'm1', seq: 1 });
  jest.spyOn(Alert, 'alert').mockImplementation(() => undefined);
});
afterEach(() => jest.restoreAllMocks());

describe('picking a file', () => {
  it('only adds it to the pending list — nothing is uploaded and nothing is sent', async () => {
    const h = harness();
    await pickDocs(h, doc('plan.pdf', undefined, 2048));
    expect(h.get().pending).toHaveLength(1);
    expect(h.get().pending[0]).toMatchObject({ name: 'plan.pdf', size: 2048, status: 'ready', ratio: 0 });
    expect(h.get().hasPending).toBe(true);
    expect(h.get().phase).toBe('idle');
    await flush();
    expect(mockUpload).not.toHaveBeenCalled();
    expect(send).not.toHaveBeenCalled();
  });

  it('a picked image gets a local preview; a document does not', async () => {
    const h = harness();
    await pickDocs(h, doc('pic.png'), doc('plan.pdf'));
    expect(h.get().pending.map((p) => [p.name, p.previewUri])).toEqual([
      ['pic.png', 'file:///cache/pic.png'],
      ['plan.pdf', undefined],
    ]);
  });

  it('keeps several attachments, in the order picked', async () => {
    const h = harness();
    await pickDocs(h, doc('a.pdf'), doc('b.pdf'));
    await pickDocs(h, doc('c.pdf'));
    expect(h.get().pending.map((p) => p.name)).toEqual(['a.pdf', 'b.pdf', 'c.pdf']);
  });

  it('picking the same file twice does not make a second attachment (or a second upload)', async () => {
    const h = harness();
    await pickDocs(h, doc('a.pdf'));
    await pickDocs(h, doc('a.pdf'));
    expect(h.get().pending).toHaveLength(1);
  });

  it('refuses a file over the size limit with a reason, and keeps nothing', async () => {
    const h = harness();
    await pickDocs(h, doc('huge.bin', undefined, 101 * 1024 * 1024));
    expect(h.get().pending).toHaveLength(0);
    expect(Alert.alert).toHaveBeenCalledTimes(1);
  });

  it('a cancelled picker changes nothing', async () => {
    const h = harness();
    mockPickDoc.mockResolvedValueOnce({ canceled: true, assets: null });
    await act(async () => {
      await h.get().pickFiles();
    });
    expect(h.get().pending).toEqual([]);
  });
});

describe('Send', () => {
  it('uploads, then sends ONE media message with the server ids, then commits — exactly once', async () => {
    mockUpload.mockResolvedValue(uploadedAs('att-1', 'plan.pdf'));
    const h = harness();
    await pickDocs(h, doc('plan.pdf'));
    let result: any;
    await act(async () => {
      result = await h.get().submit({ text: '' });
    });
    expect(result).toEqual({ ok: true });
    expect(mockUpload).toHaveBeenCalledTimes(1);
    expect(send).toHaveBeenCalledTimes(1);
    const env = parseChatEnvelope(send.mock.calls[0]![0]);
    expect(env).toMatchObject({ kind: 'media', items: [{ id: 'att-1', name: 'plan.pdf', mime: 'application/pdf' }] });
    expect(h.get().pending).toEqual([]); // cleared only after the send succeeded
    expect(mockCommit).toHaveBeenCalledWith('att-1');
  });

  it('sends the attachments first and the typed text as its own message, the reply marker on the first one only', async () => {
    mockUpload.mockResolvedValue(uploadedAs('att-1', 'plan.pdf'));
    const h = harness();
    await pickDocs(h, doc('plan.pdf'));
    await act(async () => {
      await h.get().submit({ text: '  see attached  ', replyToId: 'msg-9' });
    });
    expect(send).toHaveBeenCalledTimes(2);
    expect(parseChatEnvelope(send.mock.calls[0]![0])?.kind).toBe('media');
    expect(send.mock.calls[0]![1]).toBe('msg-9');
    expect(send.mock.calls[1]).toEqual(['see attached', undefined]);
  });

  it('puts every attachment in the one message', async () => {
    mockUpload.mockImplementation(async (p: any) => uploadedAs(`id-${p.file.name}`, p.file.name));
    const h = harness();
    await pickDocs(h, doc('a.pdf'), doc('b.pdf'));
    await act(async () => {
      await h.get().submit({});
    });
    expect(send).toHaveBeenCalledTimes(1);
    const env = parseChatEnvelope(send.mock.calls[0]![0]) as any;
    expect(env.items.map((i: any) => i.id)).toEqual(['id-a.pdf', 'id-b.pdf']);
  });

  it('a second press while one is running is refused: nothing is uploaded or sent twice', async () => {
    const calls = deferredUpload();
    const h = harness();
    await pickDocs(h, doc('plan.pdf'));
    let first!: Promise<any>;
    let second: any;
    await act(async () => {
      first = h.get().submit({ text: 'hi' });
      second = await h.get().submit({ text: 'hi' });
    });
    expect(second).toEqual({ ok: false, reason: 'busy' });
    await act(async () => {
      calls[0]!.resolve(uploadedAs('att-1', 'plan.pdf'));
      await first;
    });
    expect(mockUpload).toHaveBeenCalledTimes(1);
    expect(send).toHaveBeenCalledTimes(2); // the media message + the text, once each
  });

  it('reports phases: uploading while the bytes go, sending while the message goes — distinct from each other', async () => {
    const calls = deferredUpload();
    let releaseSend!: () => void;
    send.mockReturnValue(new Promise<void>((r) => (releaseSend = r)));
    const h = harness();
    await pickDocs(h, doc('plan.pdf'));
    let run!: Promise<any>;
    await act(async () => {
      run = h.get().submit({});
    });
    expect(h.get().phase).toBe('uploading');
    expect(h.get().submitting).toBe(true);
    expect(h.get().pending[0]!.status).toBe('uploading');
    await act(async () => {
      calls[0]!.resolve(uploadedAs('att-1', 'plan.pdf'));
      await flush();
    });
    expect(h.get().phase).toBe('sending');
    expect(h.get().pending[0]!.status).toBe('uploaded'); // uploaded is not sent
    await act(async () => {
      releaseSend();
      await run;
    });
    expect(h.get().phase).toBe('idle');
    expect(h.get().pending).toEqual([]);
  });

  it('an empty composer does nothing', async () => {
    const h = harness();
    let result: any;
    await act(async () => {
      result = await h.get().submit({ text: '   ' });
    });
    expect(result).toEqual({ ok: false, reason: 'empty' });
    expect(send).not.toHaveBeenCalled();
  });
});

describe('upload progress shown in the tray', () => {
  it('follows the transport ratio, never above 100%, and is 100% only once the server confirmed', async () => {
    const calls = deferredUpload();
    const h = harness();
    await pickDocs(h, doc('plan.pdf'));
    let run!: Promise<any>;
    await act(async () => {
      run = h.get().submit({});
    });
    const seen: number[] = [];
    for (const ratio of [0.1, 0.5, 0.99]) {
      await act(async () => {
        calls[0]!.params.onRatio(ratio);
      });
      seen.push(h.get().pending[0]!.ratio);
    }
    expect(seen).toEqual([0.1, 0.5, 0.99]);
    expect(h.get().pending[0]!.status).toBe('uploading');
    await act(async () => {
      calls[0]!.resolve(uploadedAs('att-1', 'plan.pdf'));
      await run;
    });
    // (the row is gone after the send; while uploaded it was exactly 1)
    expect(Math.max(...seen)).toBeLessThanOrEqual(0.99);
  });

  it('a failed upload shows no percentage — it is marked failed with the reason', async () => {
    mockUpload.mockRejectedValue(new UploadError(500, 'boom'));
    const h = harness();
    await pickDocs(h, doc('plan.pdf'));
    await act(async () => {
      await h.get().submit({});
    });
    expect(h.get().pending[0]).toMatchObject({ status: 'failed', ratio: 0 });
    expect(h.get().pending[0]!.error).toMatch(/server had a problem/i);
  });
});

describe('the X (remove) and Cancel', () => {
  it('removing a pending file before Send means it is never uploaded or sent', async () => {
    mockUpload.mockImplementation(async (p: any) => uploadedAs(`id-${p.file.name}`, p.file.name));
    const h = harness();
    await pickDocs(h, doc('keep.pdf'), doc('drop.pdf'));
    act(() => h.get().remove(h.get().pending[1]!.key));
    expect(h.get().pending.map((p) => p.name)).toEqual(['keep.pdf']);
    await act(async () => {
      await h.get().submit({});
    });
    expect(mockUpload).toHaveBeenCalledTimes(1);
    expect((parseChatEnvelope(send.mock.calls[0]![0]) as any).items.map((i: any) => i.name)).toEqual(['keep.pdf']);
  });

  it('removing a file whose upload is in progress aborts it and it is not in the message', async () => {
    const calls = deferredUpload();
    const h = harness();
    await pickDocs(h, doc('keep.pdf'), doc('drop.pdf'));
    let run!: Promise<any>;
    await act(async () => {
      run = h.get().submit({});
    });
    const dropKey = h.get().pending.find((p) => p.name === 'drop.pdf')!.key;
    await act(async () => {
      h.get().remove(dropKey);
    });
    expect(calls[1]!.params.signal.aborted).toBe(true);
    expect(h.get().pending.map((p) => p.name)).toEqual(['keep.pdf']);
    await act(async () => {
      calls[0]!.resolve(uploadedAs('att-keep', 'keep.pdf'));
      await run;
    });
    expect(send).toHaveBeenCalledTimes(1);
    expect((parseChatEnvelope(send.mock.calls[0]![0]) as any).items.map((i: any) => i.id)).toEqual(['att-keep']);
  });

  it('an upload that cannot be interrupted and completes late is ignored — the removed file is not sent', async () => {
    const calls: { resolve: (v: unknown) => void }[] = [];
    mockUpload.mockImplementation((_p: any) => new Promise((resolve) => calls.push({ resolve }))); // ignores the signal
    const h = harness();
    await pickDocs(h, doc('keep.pdf'), doc('drop.pdf'));
    let run!: Promise<any>;
    await act(async () => {
      run = h.get().submit({});
    });
    await act(async () => {
      h.get().remove(h.get().pending[1]!.key);
    });
    await act(async () => {
      calls[1]!.resolve(uploadedAs('att-drop', 'drop.pdf')); // arrives after the X
      calls[0]!.resolve(uploadedAs('att-keep', 'keep.pdf'));
      await run;
    });
    const ids = (parseChatEnvelope(send.mock.calls[0]![0]) as any).items.map((i: any) => i.id);
    expect(ids).toEqual(['att-keep']);
    expect(mockCommit).not.toHaveBeenCalledWith('att-drop');
  });

  it('removing the only file mid-upload sends nothing at all', async () => {
    deferredUpload();
    const h = harness();
    await pickDocs(h, doc('drop.pdf'));
    let run!: Promise<any>;
    await act(async () => {
      run = h.get().submit({});
    });
    await act(async () => {
      h.get().remove(h.get().pending[0]!.key);
      await run;
    });
    expect(send).not.toHaveBeenCalled();
    expect(h.get().pending).toEqual([]);
  });

  it('"Cancel upload" aborts what is in flight but keeps the files pending, ready to send again; nothing is sent', async () => {
    const calls = deferredUpload();
    const h = harness();
    await pickDocs(h, doc('plan.pdf'));
    let run!: Promise<any>;
    let result: any;
    await act(async () => {
      run = h.get().submit({ text: 'hello' });
    });
    await act(async () => {
      h.get().cancelUploads();
      result = await run;
    });
    expect(calls[0]!.params.signal.aborted).toBe(true);
    expect(result).toEqual({ ok: false, reason: 'cancelled' });
    expect(send).not.toHaveBeenCalled(); // not even the text: the whole Send was cancelled
    expect(h.get().pending[0]).toMatchObject({ name: 'plan.pdf', status: 'ready', ratio: 0 });
    expect(h.get().phase).toBe('idle');

    // …and it can simply be sent again.
    mockUpload.mockResolvedValue(uploadedAs('att-1', 'plan.pdf'));
    await act(async () => {
      result = await h.get().submit({ text: 'hello' });
    });
    expect(result).toEqual({ ok: true });
    expect(send).toHaveBeenCalledTimes(2);
  });

  it('once the message is on its way the X does nothing (it cannot be called back)', async () => {
    mockUpload.mockResolvedValue(uploadedAs('att-1', 'plan.pdf'));
    let releaseSend!: () => void;
    send.mockReturnValue(new Promise<void>((r) => (releaseSend = r)));
    const h = harness();
    await pickDocs(h, doc('plan.pdf'));
    let run!: Promise<any>;
    await act(async () => {
      run = h.get().submit({});
      await flush();
    });
    expect(h.get().phase).toBe('sending');
    act(() => h.get().remove(h.get().pending[0]!.key));
    expect(h.get().pending).toHaveLength(1);
    await act(async () => {
      releaseSend();
      await run;
    });
  });
});

describe('failure and retry', () => {
  it('a failed upload sends nothing, keeps every file and the text, and retrying uploads only the failed one', async () => {
    mockUpload
      .mockImplementationOnce(async (p: any) => uploadedAs('id-a', p.file.name))
      .mockRejectedValueOnce(new UploadError(0, 'network error during upload'))
      .mockImplementationOnce(async (p: any) => uploadedAs('id-b', p.file.name));
    const h = harness();
    await pickDocs(h, doc('a.pdf'), doc('b.pdf'));
    let result: any;
    await act(async () => {
      result = await h.get().submit({ text: 'x' });
    });
    expect(result).toEqual({ ok: false, reason: 'upload-failed' });
    expect(send).not.toHaveBeenCalled();
    expect(h.get().pending.map((p) => [p.name, p.status])).toEqual([['a.pdf', 'uploaded'], ['b.pdf', 'failed']]);

    await act(async () => {
      result = await h.get().submit({ text: 'x' });
    });
    expect(result).toEqual({ ok: true });
    expect(mockUpload).toHaveBeenCalledTimes(3); // a.pdf was NOT uploaded a second time
    expect((parseChatEnvelope(send.mock.calls[0]![0]) as any).items.map((i: any) => i.id)).toEqual(['id-a', 'id-b']);
    expect(send).toHaveBeenCalledTimes(2);
  });

  it('a failed SEND keeps the uploaded files for a retry that does not upload them again', async () => {
    mockUpload.mockResolvedValue(uploadedAs('att-1', 'plan.pdf'));
    send.mockRejectedValueOnce(new Error('Failed to fetch'));
    const h = harness();
    await pickDocs(h, doc('plan.pdf'));
    let result: any;
    await act(async () => {
      result = await h.get().submit({});
    });
    expect(result).toMatchObject({ ok: false, reason: 'send-failed' });
    expect(h.get().pending[0]).toMatchObject({ status: 'uploaded' });
    expect(h.get().error).toMatch(/not sent/i);
    expect(mockCommit).not.toHaveBeenCalled(); // never pin a file whose message did not go

    await act(async () => {
      result = await h.get().submit({});
    });
    expect(result).toEqual({ ok: true });
    expect(mockUpload).toHaveBeenCalledTimes(1);
    expect(send).toHaveBeenCalledTimes(2);
    expect(h.get().pending).toEqual([]);
    expect(h.get().error).toBeNull();
    expect(mockCommit).toHaveBeenCalledTimes(1);
  });

  it('if the attachments went but the text did not, the files are not offered again (no duplicate message)', async () => {
    mockUpload.mockResolvedValue(uploadedAs('att-1', 'plan.pdf'));
    send.mockResolvedValueOnce({ messageId: 'm1' }).mockRejectedValueOnce(new Error('Failed to fetch'));
    const h = harness();
    await pickDocs(h, doc('plan.pdf'));
    let result: any;
    await act(async () => {
      result = await h.get().submit({ text: 'caption', replyToId: 'r1' });
    });
    expect(result).toMatchObject({ ok: false, reason: 'text-failed' });
    expect(h.get().pending).toEqual([]); // the media message is out; it must not go again
    expect(h.get().error).toMatch(/attachments were sent/i);
    expect(mockCommit).toHaveBeenCalledWith('att-1');
  });

  it('leaving the screen mid-upload aborts it and sends nothing', async () => {
    const calls = deferredUpload();
    const h = harness();
    await pickDocs(h, doc('plan.pdf'));
    let run!: Promise<any>;
    await act(async () => {
      run = h.get().submit({ text: 'hi' });
    });
    h.unmount();
    await act(async () => {
      await run;
    });
    expect(calls[0]!.params.signal.aborted).toBe(true);
    expect(send).not.toHaveBeenCalled();
  });
});

describe('removing a picked file, and taking it back', () => {
  const names = (h: ReturnType<typeof harness>) => h.get().pending.map((p) => p.name);

  it('removes only the file asked for, keeps the order of the rest, and sends or uploads nothing', async () => {
    const h = harness();
    await pickDocs(h, doc('a.png'), doc('b.png'), doc('c.png'));
    const key = h.get().pending[1]!.key;
    act(() => h.get().remove(key));
    expect(names(h)).toEqual(['a.png', 'c.png']);
    expect(send).not.toHaveBeenCalled();
    expect(mockUpload).not.toHaveBeenCalled();
    expect(mockCommit).not.toHaveBeenCalled();
  });

  it('remembers what was removed, and Undo puts it back in the same place, ready to send', async () => {
    const h = harness();
    await pickDocs(h, doc('a.png'), doc('b.png'), doc('c.png'));
    const key = h.get().pending[1]!.key;
    act(() => h.get().remove(key));
    expect(h.get().justRemoved).toEqual({ key, name: 'b.png' });
    act(() => h.get().undoRemove());
    expect(names(h)).toEqual(['a.png', 'b.png', 'c.png']);
    expect(h.get().pending[1]).toMatchObject({ key, status: 'ready', ratio: 0 });
    expect(h.get().justRemoved).toBeNull();
  });

  it('what Undo brings back is sent like any other picked file', async () => {
    const h = harness();
    await pickDocs(h, doc('a.png'), doc('b.png'));
    const [a, b] = h.get().pending;
    act(() => h.get().remove(b!.key));
    act(() => h.get().undoRemove());
    mockUpload.mockImplementation(async (p: any) => uploadedAs(`id-${p.file.name}`, p.file.name, 'image/png'));
    await act(async () => {
      await h.get().submit();
    });
    const media = parseChatEnvelope(send.mock.calls[0]![0]);
    expect(media?.kind === 'media' && media.items.map((i) => i.name)).toEqual(['a.png', 'b.png']);
    expect(a!.key).not.toBe(b!.key);
  });

  it('a removed file is not part of the message that is sent afterwards', async () => {
    const h = harness();
    await pickDocs(h, doc('a.png'), doc('b.png'), doc('c.png'));
    act(() => h.get().remove(h.get().pending[1]!.key));
    mockUpload.mockImplementation(async (p: any) => uploadedAs(`id-${p.file.name}`, p.file.name, 'image/png'));
    await act(async () => {
      await h.get().submit();
    });
    expect(send).toHaveBeenCalledTimes(1);
    const media = parseChatEnvelope(send.mock.calls[0]![0]);
    expect(media?.kind === 'media' && media.items.map((i) => i.name)).toEqual(['a.png', 'c.png']);
    expect(mockUpload).toHaveBeenCalledTimes(2); // b.png was never uploaded
  });

  it('removing during an upload aborts it and nothing is sent for it; Undo makes it ready to send again', async () => {
    const calls = deferredUpload();
    const h = harness();
    await pickDocs(h, doc('a.png'), doc('b.png'));
    let submitting!: Promise<unknown>;
    act(() => {
      submitting = h.get().submit();
    });
    await flush();
    expect(calls).toHaveLength(2);
    const b = h.get().pending.find((p) => p.name === 'b.png')!;
    act(() => h.get().remove(b.key));
    calls[0]!.resolve(uploadedAs('id-a', 'a.png', 'image/png'));
    await act(async () => {
      await submitting;
    });
    const sentMedia = send.mock.calls[0] ? parseChatEnvelope(send.mock.calls[0][0]) : null;
    expect(sentMedia?.kind === 'media' && sentMedia.items.map((i) => i.name)).toEqual(['a.png']);
    expect(names(h)).toEqual([]); // a.png went out with the message; b.png was removed
    act(() => h.get().undoRemove());
    expect(h.get().pending[0]).toMatchObject({ name: 'b.png', status: 'ready', ratio: 0 });
  });

  it('removal never touches a message that was already sent', async () => {
    const h = harness();
    await pickDocs(h, doc('a.png'));
    mockUpload.mockImplementation(async (p: any) => uploadedAs(`id-${p.file.name}`, p.file.name, 'image/png'));
    await act(async () => {
      await h.get().submit();
    });
    expect(send).toHaveBeenCalledTimes(1);
    await pickDocs(h, doc('b.png'));
    act(() => h.get().remove(h.get().pending[0]!.key));
    expect(send).toHaveBeenCalledTimes(1);
    expect(mockCommit).toHaveBeenCalledTimes(1); // only the sent file was ever committed
    expect(mockCommit).toHaveBeenCalledWith('id-a.png');
  });

  it('Undo is only on offer for a few seconds', async () => {
    jest.useFakeTimers();
    try {
      const h = harness();
      await pickDocs(h, doc('a.png'));
      act(() => h.get().remove(h.get().pending[0]!.key));
      expect(h.get().justRemoved).not.toBeNull();
      act(() => void jest.advanceTimersByTime(7000));
      expect(h.get().justRemoved).not.toBeNull();
      act(() => void jest.advanceTimersByTime(1500));
      expect(h.get().justRemoved).toBeNull();
      act(() => h.get().undoRemove());
      expect(h.get().pending).toHaveLength(0);
    } finally {
      jest.useRealTimers();
    }
  });

  it('picking something new, or pressing Send, closes the Undo window', async () => {
    const h = harness();
    await pickDocs(h, doc('a.png'), doc('b.png'));
    act(() => h.get().remove(h.get().pending[0]!.key));
    await pickDocs(h, doc('c.png'));
    expect(h.get().justRemoved).toBeNull();
    act(() => h.get().undoRemove());
    expect(names(h)).toEqual(['b.png', 'c.png']);

    act(() => h.get().remove(h.get().pending[0]!.key));
    expect(h.get().justRemoved).not.toBeNull();
    mockUpload.mockImplementation(async (p: any) => uploadedAs(`id-${p.file.name}`, p.file.name, 'image/png'));
    await act(async () => {
      await h.get().submit();
    });
    expect(h.get().justRemoved).toBeNull();
  });

  it('does not duplicate a file that was picked again before Undo', async () => {
    const h = harness();
    await pickDocs(h, doc('a.png', 'file:///cache/same.png'));
    act(() => h.get().remove(h.get().pending[0]!.key));
    await pickDocs(h, doc('a.png', 'file:///cache/same.png'));
    expect(h.get().pending).toHaveLength(1);
    act(() => h.get().undoRemove());
    expect(h.get().pending).toHaveLength(1);
  });

  it('removing nothing-known is harmless', async () => {
    const h = harness();
    await pickDocs(h, doc('a.png'));
    act(() => h.get().remove('no-such-key'));
    expect(h.get().pending).toHaveLength(1);
    expect(h.get().justRemoved).toBeNull();
  });

  it('cancelling an upload keeps the files and sends no message', async () => {
    deferredUpload();
    const h = harness();
    await pickDocs(h, doc('a.png'));
    let submitting!: Promise<unknown>;
    act(() => {
      submitting = h.get().submit();
    });
    await flush();
    act(() => h.get().cancelUploads());
    await act(async () => {
      await submitting;
    });
    expect(send).not.toHaveBeenCalled();
    expect(h.get().pending).toHaveLength(1);
    expect(h.get().pending[0]!.status).toBe('ready');
  });
});
