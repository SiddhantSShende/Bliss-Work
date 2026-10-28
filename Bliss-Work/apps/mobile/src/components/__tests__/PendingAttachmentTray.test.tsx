import { Alert } from 'react-native';
import { act, create, type ReactTestInstance } from 'react-test-renderer';
import { attachmentViewer } from '../../attachments/attachmentViewer';
import type { PendingAttachment } from '../../hooks/useChatAttachments';
import { attachmentStatusText, PendingAttachmentTray } from '../PendingAttachmentTray';

jest.mock('lucide-react-native', () => new Proxy({}, { get: () => () => null }));
jest.mock('../../theme/ThemeProvider', () => {
  const colors = require('../../theme/themes').paletteFor('dominant', 'dark');
  return { useThemeColors: () => colors };
});

const item = (over: Partial<PendingAttachment> = {}): PendingAttachment => ({ key: 'k1', name: 'plan.pdf', size: 2048, mime: 'application/pdf', status: 'ready', ratio: 0, ...over });
const texts = (r: ReturnType<typeof create>) => r.root.findAll((n) => (n.type as unknown) === 'Text').map((t) => [t.props.children].flat().join(''));
const labelled = (r: ReturnType<typeof create>, label: string): ReactTestInstance | undefined =>
  r.root.findAll((n) => n.props.accessibilityLabel === label && typeof n.props.onPress === 'function')[0];

function render(pending: PendingAttachment[], over: Partial<Parameters<typeof PendingAttachmentTray>[0]> = {}) {
  const onRemove = jest.fn();
  const onCancelUploads = jest.fn();
  let r!: ReturnType<typeof create>;
  act(() => {
    r = create(<PendingAttachmentTray pending={pending} phase="idle" onRemove={onRemove} onCancelUploads={onCancelUploads} {...over} />);
  });
  return { r, onRemove, onCancelUploads };
}

describe('attachmentStatusText', () => {
  it('names the stage of each file honestly', () => {
    expect(attachmentStatusText(item(), 'idle')).toBe('2.0 KB · Ready to send');
    expect(attachmentStatusText(item({ status: 'uploading', ratio: 0.426 }), 'uploading')).toBe('Uploading 43%');
    expect(attachmentStatusText(item({ status: 'uploaded', ratio: 1 }), 'uploading')).toBe('2.0 KB · Uploaded · waiting to send');
    expect(attachmentStatusText(item({ status: 'uploaded', ratio: 1 }), 'sending')).toBe('2.0 KB · Sending…');
    expect(attachmentStatusText(item({ status: 'failed', error: 'No connection.' }), 'idle')).toBe('No connection.');
  });

  it('can never print more than 100%, whatever number it is given', () => {
    for (const ratio of [1, 1.7, 2, 25, Number.POSITIVE_INFINITY]) {
      const text = attachmentStatusText(item({ status: 'uploading', ratio }), 'uploading');
      const pct = Number(/(\d+)%/.exec(text)?.[1] ?? NaN);
      expect(pct).toBeLessThanOrEqual(100);
    }
  });
});

describe('PendingAttachmentTray', () => {
  it('shows each picked file with its name, size and status, and renders nothing when there are none', () => {
    const { r } = render([item(), item({ key: 'k2', name: 'photo.png', mime: 'image/png', size: 1048576 })]);
    const t = texts(r).join('|');
    expect(t).toContain('plan.pdf');
    expect(t).toContain('2.0 KB');
    expect(t).toContain('photo.png');
    expect(t).toContain('1.0 MB');
    expect(render([]).r.toJSON()).toBeNull();
  });

  it('every file has a remove X, and pressing it removes THAT file', () => {
    const { r, onRemove } = render([item(), item({ key: 'k2', name: 'photo.png' })]);
    expect(labelled(r, 'Remove plan.pdf')).toBeDefined();
    act(() => labelled(r, 'Remove photo.png')!.props.onPress());
    expect(onRemove).toHaveBeenCalledWith('k2');
    expect(onRemove).toHaveBeenCalledTimes(1);
  });

  it('keeps the X while a file uploads (that is how an upload is cancelled), and shows a progress bar within 0..100', () => {
    const { r } = render([item({ status: 'uploading', ratio: 0.4 })], { phase: 'uploading' });
    expect(labelled(r, 'Remove plan.pdf')).toBeDefined();
    const bar = r.root.findAll((n) => n.props.accessibilityRole === 'progressbar')[0]!;
    expect(bar.props.accessibilityValue).toEqual({ min: 0, max: 100, now: 40 });
    const over = render([item({ status: 'uploading', ratio: 2 })], { phase: 'uploading' }).r;
    expect(over.root.findAll((n) => n.props.accessibilityRole === 'progressbar')[0]!.props.accessibilityValue.now).toBe(100);
  });

  it('offers "Cancel upload" only while uploading, and it cancels', () => {
    const idle = render([item()]);
    expect(labelled(idle.r, 'Cancel upload')).toBeUndefined();
    const up = render([item({ status: 'uploading', ratio: 0.2 })], { phase: 'uploading' });
    act(() => labelled(up.r, 'Cancel upload')!.props.onPress());
    expect(up.onCancelUploads).toHaveBeenCalledTimes(1);
  });

  it('once the message itself is being sent there is no X and no Cancel — it cannot be called back', () => {
    const { r } = render([item({ status: 'uploaded', ratio: 1 })], { phase: 'sending' });
    expect(labelled(r, 'Remove plan.pdf')).toBeUndefined();
    expect(labelled(r, 'Cancel upload')).toBeUndefined();
    expect(texts(r).join('|')).toContain('Sending…');
  });

  it('a failed file shows why, with no percentage, and says how to retry', () => {
    const { r } = render([item({ status: 'failed', error: 'The server had a problem.', ratio: 0 })]);
    const t = texts(r).join('|');
    expect(t).toContain('The server had a problem.');
    expect(t).not.toMatch(/\d+%/);
    expect(t).toMatch(/Tap Send to retry/);
  });

  it('a failed send shows its reason and that Send tries again', () => {
    const { r } = render([item({ status: 'uploaded', ratio: 1 })], { error: 'Uploaded, but the message was not sent. No connection.' });
    expect(texts(r).join('|')).toMatch(/message was not sent[\s\S]*Tap Send to try again/);
  });
});

const photo = (n: number, over: Partial<PendingAttachment> = {}): PendingAttachment => ({
  key: `p${n}`, name: `photo-${n}.jpg`, size: 2048, mime: 'image/jpeg', previewUri: `file:///cache/${n}.jpg`, status: 'ready', ratio: 0, ...over,
});
const press = (r: ReturnType<typeof create>, label: string) => act(() => labelled(r, label)!.props.onPress());

describe('looking at what you picked', () => {
  beforeEach(() => {
    jest.spyOn(Alert, 'alert').mockImplementation(() => undefined);
  });
  afterEach(() => {
    act(() => attachmentViewer.close());
    jest.restoreAllMocks();
  });

  it('tapping a photo opens a full-screen preview of ALL the picked photos, on the one tapped', () => {
    const { r, onRemove } = render([photo(1), item(), photo(2), photo(3)]);
    press(r, 'Preview photo-2.jpg');
    const state = attachmentViewer.get() as { kind: string; images: { pendingKey: string }[]; index: number; pending: { onRemove: (k: string) => void } };
    expect(state.kind).toBe('image');
    expect(state.images.map((i) => i.pendingKey)).toEqual(['p1', 'p2', 'p3']); // the PDF is not a photo
    expect(state.index).toBe(1);
    state.pending.onRemove('p3');
    expect(onRemove).toHaveBeenCalledWith('p3');
  });

  it('previewing sends and removes nothing', () => {
    const { r, onRemove } = render([photo(1)]);
    press(r, 'Preview photo-1.jpg');
    expect(onRemove).not.toHaveBeenCalled();
  });

  it('only photos can be previewed — a document has no preview button', () => {
    const { r } = render([item()]);
    expect(labelled(r, 'Preview plan.pdf')).toBeUndefined();
  });

  it('tells the person that nothing is sent until Send, and how to preview and remove', () => {
    const { r } = render([photo(1)]);
    const t = texts(r).join('|');
    expect(t).toContain('Nothing is sent until you tap Send');
    expect(t).toContain('swipe a row left to remove it');
  });
});

describe('getting rid of a picked file without the small ✕', () => {
  beforeEach(() => {
    jest.spyOn(Alert, 'alert').mockImplementation(() => undefined);
  });
  afterEach(() => jest.restoreAllMocks());

  it('the ✕ is a comfortable touch target', () => {
    const { r } = render([photo(1)]);
    const x = labelled(r, 'Remove photo-1.jpg')!;
    const style = Object.assign({}, ...[x.props.style].flat(3).filter(Boolean));
    expect(style.width).toBeGreaterThanOrEqual(36);
    expect(style.height).toBeGreaterThanOrEqual(36);
    expect(x.props.hitSlop).toBeGreaterThanOrEqual(8);
  });

  it('every row can be swiped: it hides a Remove action behind the row until pulled aside', () => {
    const { r } = render([photo(1), item()]);
    expect(labelled(r, 'Confirm removing photo-1.jpg')).toBeDefined();
    expect(labelled(r, 'Confirm removing plan.pdf')).toBeDefined();
    // the swipe wrapper is a PanResponder on the row, claimed only by a clearly horizontal drag
    expect(r.root.findAll((n) => typeof n.props.onMoveShouldSetResponder === 'function').length).toBeGreaterThanOrEqual(2);
  });

  it('pressing and holding a photo offers Preview, Remove from message, and Cancel', () => {
    const { r, onRemove } = render([photo(1)]);
    const row = r.root.findAll((n) => typeof n.props.onLongPress === 'function')[0]!;
    act(() => row.props.onLongPress());
    const [title, message, actions] = (Alert.alert as jest.Mock).mock.calls[0]!;
    expect(title).toBe('photo-1.jpg');
    expect(message).toMatch(/not been sent/);
    expect(actions.map((a: { text: string }) => a.text)).toEqual(['Preview', 'Remove from message', 'Cancel']);
    act(() => actions[1].onPress());
    expect(onRemove).toHaveBeenCalledWith('p1');
  });

  it('a document\'s menu has no Preview', () => {
    const { r } = render([item()]);
    act(() => r.root.findAll((n) => typeof n.props.onLongPress === 'function')[0]!.props.onLongPress());
    expect((Alert.alert as jest.Mock).mock.calls[0]![2].map((a: { text: string }) => a.text)).toEqual(['Remove from message', 'Cancel']);
  });

  it('while the message is being sent nothing can be removed, swiped or previewed-then-removed', () => {
    const { r } = render([photo(1)], { phase: 'sending' });
    expect(labelled(r, 'Remove photo-1.jpg')).toBeUndefined();
    expect(labelled(r, 'Confirm removing photo-1.jpg')).toBeUndefined();
    expect(r.root.findAll((n) => typeof n.props.onLongPress === 'function')).toHaveLength(0);
  });
});

describe('taking a removal back', () => {
  it('shows what was removed with an Undo, and Undo calls back', () => {
    const onUndo = jest.fn();
    const { r } = render([photo(2)], { justRemoved: { name: 'photo-1.jpg' }, onUndo });
    expect(texts(r)).toContain('Removed photo-1.jpg');
    press(r, 'Undo removing photo-1.jpg');
    expect(onUndo).toHaveBeenCalledTimes(1);
  });

  it('still shows the Undo when the last file was removed and the list is empty', () => {
    const { r } = render([], { justRemoved: { name: 'photo-1.jpg' }, onUndo: jest.fn() });
    expect(texts(r)).toContain('Removed photo-1.jpg');
    expect(labelled(r, 'Undo removing photo-1.jpg')).toBeDefined();
  });

  it('shows nothing at all with no files and nothing to undo', () => {
    expect(render([]).r.toJSON()).toBeNull();
  });
});
