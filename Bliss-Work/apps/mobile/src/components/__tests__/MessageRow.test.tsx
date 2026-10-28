import { NativeModules, Platform } from 'react-native';
import { act, create, type ReactTestInstance } from 'react-test-renderer';
import { encodeLocation, encodeMedia, type MediaItem } from '@taskboard/app/chatEnvelope';
import { attachmentViewer } from '../../attachments/attachmentViewer';
import { __resetDownloadsForTests } from '../../attachments/downloadAttachment';
import { MessageRow } from '../MessageRow';
import { drag, horizontal, vertical } from '../../test-utils/touch';

jest.mock('lucide-react-native', () => new Proxy({}, { get: () => () => null }));
jest.mock('expo-linear-gradient', () => {
  const { View } = require('react-native');
  return { LinearGradient: ({ children, style }: { children: unknown; style?: unknown }) => <View style={style as never}>{children}</View> };
});
jest.mock('../../theme/ThemeProvider', () => {
  const colors = require('../../theme/themes').paletteFor('dominant', 'dark');
  return { useThemeColors: () => colors };
});
jest.mock('../../calls/CallProvider', () => ({ useCalls: () => ({ openCallLink: () => false }) }));
jest.mock('@taskboard/app/lib/runtime', () => ({ useRuntime: () => ({ api: { attachmentLinks: jest.fn(async () => []), mediaUrl: (p: string) => p } }) }));

const image: MediaItem = { id: 'img1', name: 'photo.jpg', size: 2048, mime: 'image/jpeg' };
const file: MediaItem = { id: 'f1', name: 'report.pdf', size: 4096, mime: 'application/pdf' };
const urls: Record<string, string> = { img1: 'https://signed/img1', f1: 'https://signed/f1' };
const urlFor = (id: string | undefined) => (id ? urls[id] : undefined);

const messages = {
  text: { body: 'hello there' },
  link: { body: 'read https://example.com/page now' },
  image: { body: encodeMedia([image]) },
  file: { body: encodeMedia([file]) },
  both: { body: encodeMedia([image, file]) },
  location: { body: encodeLocation({ lat: 12.9, lng: 77.6, label: 'Office' }) },
};

function render(message: { body: string; deletedForAll?: boolean }, over: Partial<Parameters<typeof MessageRow>[0]> = {}) {
  const onLongPress = jest.fn();
  const onSwipeReply = jest.fn();
  let r!: ReturnType<typeof create>;
  act(() => {
    r = create(
      <MessageRow
        message={message}
        mine={false}
        time="10:00"
        urlFor={urlFor}
        isResolved
        reactions={[]}
        onToggleReaction={jest.fn()}
        selectionMode={false}
        selected={false}
        onToggleSelected={jest.fn()}
        onLongPress={onLongPress}
        onSwipeReply={onSwipeReply}
        {...over}
      />,
    );
  });
  // The renderer's View.measureInWindow is a silent mock; make it answer, as the real one does, so a long press can report where the message is.
  for (const n of r.root.findAll((x) => typeof (x.instance as { measureInWindow?: unknown } | null)?.measureInWindow === 'function')) {
    (n.instance as { measureInWindow: jest.Mock }).measureInWindow.mockImplementation((cb: (x: number, y: number, w: number, h: number) => void) => cb(10, 20, 200, 50));
  }
  return { r, onLongPress, onSwipeReply };
}

/** React Native wraps Pressable/Text in memo/forwardRef, so `n.type === Pressable` never matches: go by name. */
const nameOf = (n: ReactTestInstance): string => {
  const t = n.type as unknown as { displayName?: string; name?: string; type?: { name?: string } } | string;
  return typeof t === 'string' ? t : (t.displayName ?? t.name ?? t.type?.name ?? '');
};
const isPressable = (n: ReactTestInstance) => nameOf(n) === 'Pressable';
/** Everything a finger can press inside the row: Pressables and Texts that handle onPress. */
const touchables = (r: ReturnType<typeof create>): ReactTestInstance[] =>
  r.root.findAll((n) => (isPressable(n) || nameOf(n) === 'Text') && typeof n.props.onPress === 'function');
const byLabel = (r: ReturnType<typeof create>, label: string) => r.root.findAll((n) => isPressable(n) && n.props.accessibilityLabel === label)[0];

beforeEach(() => {
  attachmentViewer.close();
  __resetDownloadsForTests();
});

describe('a long press reports where the message is', () => {
  it('hands the row handler the measured position, so the popup can anchor to the message', () => {
    const { r, onLongPress } = render(messages.text);
    const outer = r.root.findAll((n) => isPressable(n) && typeof n.props.onLongPress === 'function')[0]!;
    act(() => outer.props.onLongPress());
    expect(onLongPress).toHaveBeenCalledWith({ x: 10, y: 20, width: 200, height: 50 });
  });
});

describe('long-pressing a message opens the reactions (the row handler is reachable from everywhere on the bubble)', () => {
  for (const [kind, message] of Object.entries(messages)) {
    it(`${kind}: every touchable inside the bubble also handles a long press, and it reaches the row's handler`, () => {
      const { r, onLongPress } = render(message);
      const list = touchables(r);
      // Not vacuous: every kind except bare text has something inside the bubble that can be pressed.
      if (kind !== 'text') expect(list.length).toBeGreaterThan(0);
      // Every pressable thing in the bubble must pass a long press on, or holding it would do nothing.
      for (const node of list) {
        expect(typeof node.props.onLongPress).toBe('function');
      }
      for (const node of list) act(() => node.props.onLongPress());
      expect(onLongPress).toHaveBeenCalledTimes(list.length);
    });
  }

  it('plain text: the row itself handles the long press', () => {
    const { r, onLongPress } = render(messages.text);
    const outer = r.root.findAll((n) => isPressable(n) && typeof n.props.onLongPress === 'function')[0]!;
    expect(outer).toBeDefined();
    act(() => outer.props.onLongPress());
    expect(onLongPress).toHaveBeenCalledTimes(1);
  });

  it('uses one long-press delay everywhere so image, file, link and text feel the same', () => {
    const { r } = render(messages.both);
    const pressables = touchables(r).filter(isPressable);
    expect(pressables.length).toBeGreaterThanOrEqual(3); // image tile, file row, two download buttons
    expect([...new Set(pressables.map((n) => n.props.delayLongPress))]).toEqual([300]);
  });

  it('while selecting messages the bubble does not open the reactions menu', () => {
    const { r } = render(messages.image, { selectionMode: true });
    expect(touchables(r).length).toBeGreaterThan(0);
    for (const node of touchables(r)) expect(node.props.onLongPress).toBeUndefined();
  });
});

describe('a normal tap still opens things', () => {
  it('tapping an image opens it in the viewer', () => {
    const { r, onLongPress } = render(messages.image);
    const tile = touchables(r).find((n) => isPressable(n) && !n.props.accessibilityLabel)!;
    expect(tile).toBeDefined();
    act(() => tile.props.onPress());
    expect(attachmentViewer.get()).toMatchObject({ kind: 'image', index: 0 });
    expect(onLongPress).not.toHaveBeenCalled();
  });

  it('tapping a file opens its details; holding it opens the reactions instead and leaves the viewer closed', () => {
    const { r, onLongPress } = render(messages.file);
    const row = touchables(r).find((n) => isPressable(n) && !n.props.accessibilityLabel)!;
    expect(row).toBeDefined();
    act(() => row.props.onLongPress());
    expect(onLongPress).toHaveBeenCalledTimes(1);
    expect(attachmentViewer.get()).toBeNull();
    act(() => row.props.onPress());
    expect(attachmentViewer.get()).toMatchObject({ kind: 'details', id: 'f1', name: 'report.pdf' });
  });
});

describe('download controls', () => {
  const native = { download: jest.fn(), cancel: jest.fn(), addListener: jest.fn(), removeListeners: jest.fn() };
  beforeEach(() => {
    native.download.mockReset();
    native.download.mockResolvedValue({ uri: 'content://x', fileName: 'report.pdf', bytes: 4096 });
    jest.replaceProperty(Platform, 'OS', 'android');
    jest.spyOn(Platform, 'Version', 'get').mockReturnValue(34); // Android 14: no storage permission involved
    (NativeModules as any).AttachmentDownload = native;
  });
  afterEach(() => {
    delete (NativeModules as any).AttachmentDownload;
    jest.restoreAllMocks();
  });

  it('an image and a file each get a Download button; a message with neither does not', () => {
    expect(byLabel(render(messages.image).r, 'Download photo.jpg')).toBeDefined();
    expect(byLabel(render(messages.file).r, 'Download report.pdf')).toBeDefined();
    const both = render(messages.both).r;
    expect(byLabel(both, 'Download photo.jpg')).toBeDefined();
    expect(byLabel(both, 'Download report.pdf')).toBeDefined();
    expect(touchables(render(messages.text).r).filter((n) => /^Download/.test(n.props.accessibilityLabel ?? ''))).toHaveLength(0);
  });

  it('no button while the link is not available (nothing to download yet)', () => {
    const { r } = render(messages.file, { urlFor: () => undefined, isResolved: true });
    expect(byLabel(r, 'Download report.pdf')).toBeUndefined();
  });

  it('pressing Download saves THAT attachment from its own signed url with its original name — and does not open the viewer', async () => {
    const { r } = render(messages.file);
    await act(async () => {
      byLabel(r, 'Download report.pdf')!.props.onPress();
    });
    expect(native.download).toHaveBeenCalledWith('f1', 'https://signed/f1', 'report.pdf', 'application/pdf', 4096);
    expect(attachmentViewer.get()).toBeNull();
  });

  it('long-pressing the Download button still opens the reactions', () => {
    const { r, onLongPress } = render(messages.file);
    act(() => byLabel(r, 'Download report.pdf')!.props.onLongPress());
    expect(onLongPress).toHaveBeenCalledTimes(1);
  });
});

describe('swipe right to reply', () => {
  const panHandlers = (r: ReturnType<typeof create>) => r.root.findAll((n) => typeof n.props.onMoveShouldSetResponder === 'function')[0]?.props;
  const inAct = (fn: () => void) => act(fn);

  for (const [kind, message] of Object.entries({ text: messages.text, image: messages.image, file: messages.file })) {
    it(`${kind}: swiping right replies to that message`, () => {
      const { r, onSwipeReply } = render(message);
      inAct(() => drag(panHandlers(r), horizontal(200)));
      expect(onSwipeReply).toHaveBeenCalledTimes(1);
    });
  }

  it('works the same on my own messages', () => {
    const { r, onSwipeReply } = render(messages.text, { mine: true });
    inAct(() => drag(panHandlers(r), horizontal(200)));
    expect(onSwipeReply).toHaveBeenCalledTimes(1);
  });

  it('a short drift sideways or a vertical scroll over a message does not reply', () => {
    const { r, onSwipeReply } = render(messages.image);
    inAct(() => drag(panHandlers(r), horizontal(10)));
    inAct(() => drag(panHandlers(r), vertical(300, 30)));
    expect(onSwipeReply).not.toHaveBeenCalled();
  });

  it('swiping never fires the long press or opens an attachment', () => {
    const { r, onLongPress } = render(messages.image);
    inAct(() => drag(panHandlers(r), horizontal(200)));
    expect(onLongPress).not.toHaveBeenCalled();
    expect(attachmentViewer.get()).toBeNull();
  });

  it('has no swipe on a deleted message, or when the screen does not offer it', () => {
    expect(panHandlers(render({ body: 'x', deletedForAll: true }).r)).toBeUndefined();
    expect(panHandlers(render(messages.text, { onSwipeReply: undefined }).r)).toBeUndefined();
  });

  it('is switched off while selecting messages — the wrapper stays mounted, a drag just does nothing', () => {
    const { r, onSwipeReply } = render(messages.text, { selectionMode: true });
    inAct(() => drag(panHandlers(r), horizontal(200)));
    expect(onSwipeReply).not.toHaveBeenCalled();
  });
});

describe('selecting a message', () => {
  it('while selecting, a tap toggles the row, a long press does nothing, and an unselectable row ignores taps', () => {
    const onToggle = jest.fn();
    const onLongPress = jest.fn();
    let r!: ReturnType<typeof create>;
    act(() => {
      r = create(
        <MessageRow message={messages.text} mine={false} time="10:00" isResolved reactions={[]} onToggleReaction={jest.fn()} selectionMode selected={false} onToggleSelected={onToggle} onLongPress={onLongPress} />,
      );
    });
    const row = r.root.findAll((n) => isPressable(n) && n.props.accessibilityRole === 'checkbox')[0]!;
    act(() => row.props.onPress());
    expect(onToggle).toHaveBeenCalledTimes(1);
    expect(row.props.onLongPress).toBeUndefined();
    act(() => {
      r.update(
        <MessageRow message={messages.text} mine={false} time="10:00" isResolved reactions={[]} onToggleReaction={jest.fn()} selectionMode selected={false} selectable={false} onToggleSelected={onToggle} onLongPress={onLongPress} />,
      );
    });
    const dim = r.root.findAll((n) => isPressable(n) && n.props.accessibilityRole === 'checkbox')[0]!;
    expect(dim.props.disabled).toBe(true);
    expect(dim.props.onPress).toBeUndefined();
  });
});

describe('channel read indicator on my own message', () => {
  const sees = (r: ReturnType<typeof create>) => r.root.findAll((n) => isPressable(n) && /^(Seen by|Sent\.|Sending)/.test(n.props.accessibilityLabel ?? ''));
  const label = (r: ReturnType<typeof create>) => r.root.findAll((n) => n.props.accessibilityLabel && /^(Seen by|Sent\.|Sending)/.test(n.props.accessibilityLabel)).map((n) => n.props.accessibilityLabel)[0];
  const texts = (r: ReturnType<typeof create>) => r.root.findAll((n) => (n.type as unknown) === 'Text').map((t) => [t.props.children].flat().join(''));

  it('shows "Seen by 3" on my message and opens the list when tapped', () => {
    const onOpenSeenBy = jest.fn();
    const { r } = render(messages.text, { mine: true, receipt: { state: 'seen', label: 'Seen by 3', a11y: 'Seen by 3. Tap to see who' }, onOpenSeenBy });
    expect(texts(r)).toContain('Seen by 3');
    const btn = byLabel(r, 'Seen by 3. Tap to see who')!;
    act(() => btn.props.onPress());
    expect(onOpenSeenBy).toHaveBeenCalledTimes(1);
  });

  it('long-pressing the indicator still opens the message menu (reactions), like everything else in the bubble', () => {
    const { r, onLongPress } = render(messages.text, { mine: true, receipt: { state: 'seen', label: 'Seen by 3', a11y: 'Seen by 3. Tap to see who' }, onOpenSeenBy: jest.fn() });
    act(() => byLabel(r, 'Seen by 3. Tap to see who')!.props.onLongPress());
    expect(onLongPress).toHaveBeenCalledTimes(1);
  });

  it('sent but unread: a tick and no count, still tappable to see who has not seen it', () => {
    const { r } = render(messages.text, { mine: true, receipt: { state: 'sent', a11y: 'Sent. Not seen by anyone yet. Tap for details' }, onOpenSeenBy: jest.fn() });
    expect(texts(r).some((t) => /Seen by/.test(t))).toBe(false);
    expect(sees(r)).toHaveLength(1);
  });

  it('still sending: not tappable (there is nothing on the server to ask about)', () => {
    const { r } = render(messages.text, { mine: true, receipt: { state: 'sending', a11y: 'Sending' }, onOpenSeenBy: jest.fn() });
    expect(sees(r)).toHaveLength(0);
    expect(label(r)).toBe('Sending');
  });

  it('other people\'s messages never show a read indicator', () => {
    const { r } = render(messages.text, { mine: false, receipt: { state: 'seen', label: 'Seen by 3', a11y: 'x' } });
    expect(texts(r)).not.toContain('Seen by 3');
  });

  it('without a receipt (a DM) the existing tick from the message status is drawn, unchanged', () => {
    const { r } = render({ ...messages.text, status: 'SEEN' } as never, { mine: true });
    expect(texts(r).some((t) => /Seen by/.test(t))).toBe(false);
    expect(sees(r)).toHaveLength(0);
  });

  it('while selecting messages the indicator does not open anything', () => {
    const { r } = render(messages.text, { mine: true, selectionMode: true, receipt: { state: 'seen', label: 'Seen by 3', a11y: 'Seen by 3. Tap to see who' }, onOpenSeenBy: jest.fn() });
    expect(byLabel(r, 'Seen by 3. Tap to see who')).toBeUndefined();
  });
});

