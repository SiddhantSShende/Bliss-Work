import { Alert } from 'react-native';
import { act, create, type ReactTestInstance } from 'react-test-renderer';
import { AttachmentViewerHost } from '../AttachmentViewerHost';
import { attachmentViewer, removeFromViewer, type AttachmentViewerState, type ViewerImage } from '../attachmentViewer';

jest.mock('lucide-react-native', () => {
  const { View } = require('react-native');
  return new Proxy({}, { get: (_t, name: string) => () => <View testID={`icon:${name}`} /> });
});
jest.mock('react-native-safe-area-context', () => ({ useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }) }));
jest.mock('../../theme/ThemeProvider', () => {
  const colors = require('../../theme/themes').paletteFor('dominant', 'dark');
  return { useThemeColors: () => colors };
});
jest.mock('react-native-webview', () => ({ WebView: () => null }));
jest.mock('../../components/Modal', () => ({ Modal: () => null }));
jest.mock('../../hooks/useAttachmentDownload', () => ({ useAttachmentDownload: () => jest.fn() }));
jest.mock('../downloadAttachment', () => ({ cancelDownload: jest.fn(), useDownloadState: () => undefined }));
jest.mock('../../components/DownloadButton', () => {
  const { View } = require('react-native');
  return { DownloadButton: () => <View testID="download-button" /> };
});
// The library draws the picture; what is under test is the header the app puts on it and what the callbacks do.
jest.mock('react-native-image-viewing', () => {
  const { View } = require('react-native');
  return function ImageViewer(p: { images: unknown[]; imageIndex: number; HeaderComponent: (a: { imageIndex: number }) => unknown; onRequestClose: () => void; swipeToCloseEnabled?: boolean; doubleTapToZoomEnabled?: boolean; onImageIndexChange: (i: number) => void }) {
    return (
      <View testID="image-viewer" {...p}>
        {p.HeaderComponent({ imageIndex: p.imageIndex }) as never}
      </View>
    );
  };
});

const img = (n: number, over: Partial<ViewerImage> = {}): ViewerImage => ({ uri: `https://signed/${n}`, name: `photo-${n}.jpg`, ...over });
const pendingImg = (n: number): ViewerImage => ({ uri: `file:///cache/${n}.jpg`, name: `photo-${n}.jpg`, mime: 'image/jpeg', pendingKey: `k${n}` });

let r!: ReturnType<typeof create>;
const open = (state: NonNullable<AttachmentViewerState>) => {
  act(() => attachmentViewer.open(state));
  if (!r) act(() => void (r = create(<AttachmentViewerHost />)));
};
const texts = () => r.root.findAll((n) => (n.type as unknown) === 'Text').map((n) => [n.props.children].flat().filter((c) => typeof c === 'string').join(''));
const button = (label: string): ReactTestInstance | undefined => r.root.findAll((n) => n.props.accessibilityLabel === label && typeof n.props.onPress === 'function')[0];
const viewer = () => r.root.findAll((n) => n.props.testID === 'image-viewer')[0];

beforeEach(() => {
  jest.spyOn(Alert, 'alert').mockImplementation(() => undefined);
});
afterEach(() => {
  act(() => attachmentViewer.close());
  act(() => r?.unmount());
  r = undefined as never;
  jest.restoreAllMocks();
});

describe('viewing a picture that was sent or received (chats and channels)', () => {
  it('opens the full-screen viewer with zoom, double-tap zoom and swipe-down-to-close on', () => {
    open({ kind: 'image', images: [img(1)], index: 0 });
    const v = viewer()!;
    expect(v).toBeDefined();
    expect(v.props.swipeToCloseEnabled).toBe(true);
    expect(v.props.doubleTapToZoomEnabled).toBe(true);
  });

  it('has a close button and no destructive action: a sent picture can only be downloaded', () => {
    open({ kind: 'image', images: [img(1, { id: 'att-1' })], index: 0 });
    expect(button('Close')).toBeDefined();
    expect(button('Remove photo from message')).toBeUndefined();
    expect(r.root.findAll((n) => n.props.testID === 'download-button').length).toBeGreaterThan(0);
    act(() => button('Close')!.props.onPress());
    expect(attachmentViewer.get()).toBeNull();
  });

  it('shows which picture of the message this is when there are several, and nothing for one', () => {
    open({ kind: 'image', images: [img(1), img(2), img(3)], index: 1 });
    expect(texts()).toContain('photo-2.jpg');
    expect(texts()).toContain('2 of 3');
    act(() => attachmentViewer.close());
    open({ kind: 'image', images: [img(1)], index: 0 });
    expect(texts().some((t) => /\d of \d/.test(t))).toBe(false);
  });

  it('follows the swipe between pictures', () => {
    open({ kind: 'image', images: [img(1), img(2)], index: 0 });
    act(() => viewer()!.props.onImageIndexChange(1));
    expect(attachmentViewer.get()).toMatchObject({ kind: 'image', index: 1 });
  });

  it('is never marked as unsent', () => {
    open({ kind: 'image', images: [img(1), img(2)], index: 0 });
    expect(texts().join(' ')).not.toContain('Not sent yet');
  });
});

describe('previewing pictures picked but not sent yet', () => {
  const pending = (onRemove = jest.fn()) => ({ onRemove });

  it('says so, shows the position, and offers Remove instead of Download', () => {
    open({ kind: 'image', images: [pendingImg(1), pendingImg(2), pendingImg(3)], index: 1, pending: pending() });
    expect(texts()).toContain('Not sent yet · 2 of 3');
    expect(button('Remove photo from message')).toBeDefined();
    expect(r.root.findAll((n) => n.props.testID === 'download-button')).toHaveLength(0);
  });

  it('asks before removing, and Keep leaves everything as it was', () => {
    const p = pending();
    open({ kind: 'image', images: [pendingImg(1), pendingImg(2)], index: 0, pending: p });
    act(() => button('Remove photo from message')!.props.onPress());
    expect(Alert.alert).toHaveBeenCalledTimes(1);
    const [title, message, actions] = (Alert.alert as jest.Mock).mock.calls[0]!;
    expect(title).toBe('Remove this photo?');
    expect(message).toMatch(/not been sent/);
    const keep = actions.find((a: { text: string }) => a.text === 'Keep');
    act(() => keep.onPress?.());
    expect(p.onRemove).not.toHaveBeenCalled();
    expect((attachmentViewer.get() as { images: unknown[] }).images).toHaveLength(2);
  });

  it('Remove takes THAT picture out of the unsent selection and moves on to the next one', () => {
    const p = pending();
    open({ kind: 'image', images: [pendingImg(1), pendingImg(2), pendingImg(3)], index: 1, pending: p });
    act(() => button('Remove photo from message')!.props.onPress());
    const remove = (Alert.alert as jest.Mock).mock.calls[0]![2].find((a: { text: string }) => a.text === 'Remove');
    act(() => remove.onPress());
    expect(p.onRemove).toHaveBeenCalledWith('k2');
    expect(p.onRemove).toHaveBeenCalledTimes(1);
    const state = attachmentViewer.get() as { images: ViewerImage[]; index: number };
    expect(state.images.map((i) => i.pendingKey)).toEqual(['k1', 'k3']);
    expect(state.index).toBe(1);
  });

  it('removing the last picture shown steps back to the previous one', () => {
    open({ kind: 'image', images: [pendingImg(1), pendingImg(2)], index: 1, pending: pending() });
    act(() => button('Remove photo from message')!.props.onPress());
    act(() => (Alert.alert as jest.Mock).mock.calls[0]![2].find((a: { text: string }) => a.text === 'Remove').onPress());
    expect((attachmentViewer.get() as { index: number }).index).toBe(0);
  });

  it('removing the only picture closes the preview', () => {
    open({ kind: 'image', images: [pendingImg(1)], index: 0, pending: pending() });
    act(() => button('Remove photo from message')!.props.onPress());
    act(() => (Alert.alert as jest.Mock).mock.calls[0]![2].find((a: { text: string }) => a.text === 'Remove').onPress());
    expect(attachmentViewer.get()).toBeNull();
  });

  it('just looking changes nothing: closing the preview removes and sends nothing', () => {
    const p = pending();
    open({ kind: 'image', images: [pendingImg(1), pendingImg(2)], index: 0, pending: p });
    act(() => button('Close')!.props.onPress());
    expect(p.onRemove).not.toHaveBeenCalled();
    expect(Alert.alert).not.toHaveBeenCalled();
  });
});

describe('removeFromViewer', () => {
  it('drops only the picture with that pending key', () => {
    const list = [pendingImg(1), pendingImg(2), img(9)];
    expect(removeFromViewer(list, 'k2').map((i) => i.name)).toEqual(['photo-1.jpg', 'photo-9.jpg']);
    expect(removeFromViewer(list, 'nope')).toHaveLength(3);
  });
});
