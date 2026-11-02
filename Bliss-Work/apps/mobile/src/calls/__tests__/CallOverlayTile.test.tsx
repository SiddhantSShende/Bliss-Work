import { act, create } from 'react-test-renderer';
import { Tile } from '../CallOverlay';
import type { RoomParticipantView } from '../roomController';
import type { ThemeColors } from '../../constants/theme';

/**
 * Regression test for CallOverlay's room-call `Tile`. It exists to catch a
 * comparator regression if/when `Tile` gets wrapped in `memo()`: every one of
 * these prop changes must still produce a new render output. Written and
 * verified against the current (unmemoized) `Tile` first, so it is a
 * meaningful baseline rather than a vacuous assertion.
 */

jest.mock('../../theme/ThemeProvider', () => ({
  useAppTheme: () => ({ isDark: mockIsDark }),
}));

jest.mock('../../components/Avatar', () => {
  const { Text: MockText } = require('react-native');
  return { Avatar: ({ name }: { name: string }) => <MockText>{`avatar:${name}`}</MockText> };
});

jest.mock('@livekit/react-native', () => {
  const { View } = require('react-native');
  return { VideoTrack: (p: Record<string, unknown>) => <View testID="video" {...p} /> };
});

jest.mock('lucide-react-native', () => {
  const { Text: MockText } = require('react-native');
  return new Proxy(
    {},
    {
      get: (_t, name: string) =>
        (props: Record<string, unknown>) => <MockText {...props}>{`icon:${name}`}</MockText>,
    },
  );
});
jest.mock('expo-blur', () => ({ BlurView: () => null }));
jest.mock('react-native-safe-area-context', () => ({ useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }) }));
jest.mock('../../components/Logo', () => ({ Logo: () => null }));
jest.mock('../../components/MemberPickerSheet', () => ({ MemberPickerSheet: () => null }));
jest.mock('../../components/glass/GlassProvider', () => ({ useGlass: () => null }));
jest.mock('../CallProvider', () => ({
  useCalls: () => ({ direct: {}, room: {} }),
  useDirectCall: () => ({ phase: 'idle' }),
  useRoomCall: () => ({ phase: 'idle', participants: [] }),
}));
jest.mock('../SlideToAnswer', () => ({ SlideToAnswer: () => null }));
jest.mock('../useCallerProfile', () => ({ useCallerProfile: () => ({ name: '', avatarUrl: undefined }) }));
jest.mock('../../meetings/MeetingRoom', () => ({ MeetingRoom: () => null }));
jest.mock('../../meetings/FloatingCall', () => ({ FloatingCall: () => null }));
jest.mock('../DirectCallScreen', () => ({ DirectCallScreen: () => null }));
jest.mock('../../meetings/MeetingPip', () => ({ CallPip: () => null, MeetingPip: () => null }));
jest.mock('../../meetings/meetingUi', () => ({ meetingUi: { minimize: () => {} }, useMeetingUi: () => ({ minimized: false, inPip: false }) }));
jest.mock('../../meetings/usePip', () => ({ usePip: () => undefined }));
jest.mock('../addPeople', () => ({
  alreadyInCallIds: () => [],
  backAction: () => 'dismiss',
  backMinimizes: () => false,
  pendingInvitees: () => [],
  summarizeOutcome: () => ({ tone: 'success', text: '' }),
}));

let mockIsDark = false;

const colorsA = { surface: '#111111', border: '#222222', accent: '#333333' } as unknown as ThemeColors;
const colorsB = { surface: '#aaaaaa', border: '#bbbbbb', accent: '#cccccc' } as unknown as ThemeColors;

const baseParticipant = (over: Partial<RoomParticipantView> = {}): RoomParticipantView => ({
  identity: 'p1',
  name: 'Ada',
  isLocal: false,
  speaking: false,
  micOn: true,
  camOn: false,
  mirror: true,
  videoRef: undefined,
  ...over,
});

function renderTile(p: RoomParticipantView, colors: ThemeColors = colorsA, w = 160, h = 200) {
  let tree!: ReturnType<typeof create>;
  act(() => {
    tree = create(<Tile p={p} w={w} h={h} colors={colors} />);
  });
  return tree;
}

describe('CallOverlay Tile', () => {
  beforeEach(() => {
    mockIsDark = false;
  });

  it('re-renders when speaking changes', () => {
    const tree = renderTile(baseParticipant({ speaking: false }));
    const before = tree.toJSON();
    act(() => tree.update(<Tile p={baseParticipant({ speaking: true })} w={160} h={200} colors={colorsA} />));
    expect(tree.toJSON()).not.toEqual(before);
  });

  it('re-renders when micOn changes (mic icon)', () => {
    const tree = renderTile(baseParticipant({ micOn: true }));
    const before = JSON.stringify(tree.toJSON());
    act(() => tree.update(<Tile p={baseParticipant({ micOn: false })} w={160} h={200} colors={colorsA} />));
    expect(JSON.stringify(tree.toJSON())).not.toEqual(before);
  });

  it('re-renders when participant identity/name changes', () => {
    const tree = renderTile(baseParticipant({ identity: 'p1', name: 'Ada' }));
    const before = JSON.stringify(tree.toJSON());
    act(() => tree.update(<Tile p={baseParticipant({ identity: 'p2', name: 'Grace' })} w={160} h={200} colors={colorsA} />));
    expect(JSON.stringify(tree.toJSON())).not.toEqual(before);
  });

  it('re-renders when camOn/videoRef toggles between avatar and video track', () => {
    const tree = renderTile(baseParticipant({ camOn: false, videoRef: undefined }));
    const before = JSON.stringify(tree.toJSON());
    act(() => tree.update(<Tile p={baseParticipant({ camOn: true, videoRef: { id: 'trk' } })} w={160} h={200} colors={colorsA} />));
    expect(JSON.stringify(tree.toJSON())).not.toEqual(before);
  });

  it('re-renders when isLocal changes (label text "You" vs name)', () => {
    const tree = renderTile(baseParticipant({ isLocal: false }));
    const before = JSON.stringify(tree.toJSON());
    act(() => tree.update(<Tile p={baseParticipant({ isLocal: true })} w={160} h={200} colors={colorsA} />));
    expect(JSON.stringify(tree.toJSON())).not.toEqual(before);
  });

  it('re-renders when mirror changes while camOn with a video track', () => {
    const p = baseParticipant({ camOn: true, videoRef: { id: 'trk' }, isLocal: true, mirror: true });
    const tree = renderTile(p);
    const before = JSON.stringify(tree.toJSON());
    act(() => tree.update(<Tile p={{ ...p, mirror: false }} w={160} h={200} colors={colorsA} />));
    expect(JSON.stringify(tree.toJSON())).not.toEqual(before);
  });

  it('re-renders when w/h change', () => {
    const p = baseParticipant();
    const tree = renderTile(p, colorsA, 160, 200);
    const before = JSON.stringify(tree.toJSON());
    act(() => tree.update(<Tile p={p} w={220} h={260} colors={colorsA} />));
    expect(JSON.stringify(tree.toJSON())).not.toEqual(before);
  });

  it('re-renders when the colors object changes', () => {
    const p = baseParticipant();
    const tree = renderTile(p, colorsA);
    const before = JSON.stringify(tree.toJSON());
    act(() => tree.update(<Tile p={p} w={160} h={200} colors={colorsB} />));
    expect(JSON.stringify(tree.toJSON())).not.toEqual(before);
  });
});
