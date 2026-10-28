import { useEffect, useMemo, useRef } from 'react';
import { Animated, PanResponder, Pressable, StyleSheet, Text, View, useWindowDimensions } from 'react-native';
import { ChevronUp, Mic, MicOff } from 'lucide-react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { useCalls, useDirectCall, useRoomCall } from '../calls/CallProvider';
import { NAV_BOTTOM_GAP, NAV_HEIGHT, NAV_TOP_GAP } from '../navigation/tabBarMetrics';
import { clampPosition, boundsFor, defaultPosition, dragTo, isDrag, type Point, type Size } from './floatingWindow';
import { formatElapsed, pickStage } from './layout';
import { meetingUi } from './meetingUi';
import { CallPip, MeetingPip } from './MeetingPip';
import { useMeetingSkin } from './skin';
import { useClock } from './useClock';

/** An audio call is a slim pill; a call with someone's video (or a shared screen) is a small video card. */
const PILL: Size = { w: 224, h: 48 };
const CARD: Size = { w: 112, h: 160 };

/** Where the user last left the window, so minimizing again puts it back there. Session-only, not persisted. */
let lastPosition: Point | null = null;

/** Tests only: forget where the window was left. */
export function __resetFloatingCallForTests(): void {
  lastPosition = null;
}

/**
 * The minimized call: a small window that floats over whatever BlissWork screen is open, can be dragged anywhere
 * on screen, and returns to the full call when tapped. It is only a different view of the SAME running call —
 * nothing here creates, restarts or touches the call session, so the microphone, camera, remote participant and
 * elapsed time carry on exactly as they were.
 *
 * It lives inside the app. An ordinary React Native view cannot float over other Android apps (that would need
 * the "display over other apps" permission, which BlissWork does not ask for); leaving the app is covered by the
 * system Picture-in-Picture window instead (pip.ts).
 *
 * Dragging: a touch that moves more than a few pixels becomes a drag (the buttons inside hand the gesture over
 * and do not fire); a touch that does not is a tap. The window is kept inside the safe area, below the status
 * bar and above the bottom navigation, and is re-fitted when the screen rotates or the window changes size.
 */
export function FloatingCall() {
  const skin = useMeetingSkin();
  const insets = useSafeAreaInsets();
  const screen = useWindowDimensions();
  const room = useRoomCall();
  const direct = useDirectCall();
  const { room: rc, direct: dc } = useCalls();

  const inRoom = room.phase !== 'idle';
  const title = inRoom ? room.title || (room.adhoc ? 'Conference call' : 'Meeting') : direct.peerName || 'Call';
  const since = inRoom ? room.connectedAt : direct.connectedAt;
  const micOn = inRoom ? room.micOn : direct.micOn;
  const now = useClock(!!since);
  const toggleMic = () => (inRoom ? void rc.toggleMic() : dc.toggleMic());

  const stage = useMemo(() => pickStage(room.participants), [room.participants]);
  const hasVideo = inRoom
    ? !!stage.stage && (stage.stageIsScreen ? !!stage.stage.screenRef : !!stage.stage.camOn && !!stage.stage.videoRef)
    : (direct.peerCamOn || direct.peerSharing) && !!direct.remoteStream;
  const size = hasVideo ? CARD : PILL;

  const bounds = useMemo(
    () => boundsFor(screen, insets, NAV_TOP_GAP + NAV_HEIGHT + NAV_BOTTOM_GAP),
    [screen.width, screen.height, insets.top, insets.bottom, insets.left, insets.right], // eslint-disable-line react-hooks/exhaustive-deps
  );

  // The position lives in an Animated value (moved on the native side while dragging) mirrored in a ref.
  const current = useRef<Point>(clampPosition(lastPosition ?? defaultPosition(size, bounds), size, bounds));
  const pos = useRef(new Animated.ValueXY(current.current)).current;
  const start = useRef<Point>(current.current);
  // The PanResponder is created once, so it reads the latest geometry through refs.
  const sizeRef = useRef(size);
  sizeRef.current = size;
  const boundsRef = useRef(bounds);
  boundsRef.current = bounds;

  // Rotation, a different window size (audio <-> video) or new insets: bring the window back fully on screen.
  useEffect(() => {
    const fitted = clampPosition(current.current, size, bounds);
    if (fitted.x !== current.current.x || fitted.y !== current.current.y) {
      current.current = fitted;
      lastPosition = fitted;
      pos.setValue(fitted);
    }
  }, [size, bounds, pos]);

  const pan = useRef(
    PanResponder.create({
      onStartShouldSetPanResponder: () => false,
      // Claim the touch only once it has clearly moved; until then it belongs to the tap / the mic button.
      onMoveShouldSetPanResponder: (_e, g) => isDrag(g.dx, g.dy),
      onPanResponderTerminationRequest: () => false,
      onPanResponderGrant: () => {
        start.current = current.current;
      },
      onPanResponderMove: (_e, g) => {
        const next = dragTo(start.current, g.dx, g.dy, sizeRef.current, boundsRef.current);
        current.current = next;
        pos.setValue(next);
      },
      onPanResponderRelease: () => {
        lastPosition = current.current;
      },
      onPanResponderTerminate: () => {
        lastPosition = current.current;
      },
    }),
  ).current;

  const elapsed = since ? formatElapsed(now - since) : null;
  const mic = (
    <Pressable
      onPress={toggleMic}
      hitSlop={8}
      accessibilityRole="button"
      accessibilityLabel={micOn ? 'Mute' : 'Unmute'}
      style={hasVideo ? styles.micCard : styles.mic}
    >
      {micOn ? <Mic size={16} color={hasVideo ? '#fff' : skin.accentInk} /> : <MicOff size={16} color={hasVideo ? '#fff' : skin.accentInk} />}
    </Pressable>
  );

  return (
    <View style={StyleSheet.absoluteFill} pointerEvents="box-none">
      <Animated.View
        {...pan.panHandlers}
        style={[styles.window, { width: size.w, height: size.h, borderRadius: hasVideo ? 16 : size.h / 2, left: pos.x, top: pos.y }]}
      >
        <Pressable
          onPress={() => meetingUi.restore()}
          accessibilityRole="button"
          accessibilityLabel={`Return to ${title}`}
          accessibilityHint="Opens the full call. Drag to move this window."
          style={[styles.fill, { borderRadius: hasVideo ? 16 : size.h / 2, backgroundColor: hasVideo ? skin.gradient[0] : skin.accent }]}
        >
          {hasVideo ? (
            <>
              {inRoom ? <MeetingPip room={room} /> : <CallPip call={direct} />}
              <View style={styles.cardBar} pointerEvents="box-none">
                <Text style={styles.cardTime} numberOfLines={1}>
                  {elapsed ?? title}
                </Text>
                {mic}
              </View>
            </>
          ) : (
            <View style={styles.pill}>
              <View style={styles.dot} />
              <Text style={[styles.title, { color: skin.accentInk }]} numberOfLines={1}>
                {title}
              </Text>
              {elapsed ? <Text style={[styles.time, { color: skin.accentInk }]}>{elapsed}</Text> : null}
              {mic}
              <ChevronUp size={18} color={skin.accentInk} />
            </View>
          )}
        </Pressable>
      </Animated.View>
    </View>
  );
}

const styles = StyleSheet.create({
  // Positioned by the Animated left/top (not a transform): video inside it is drawn on an Android surface that
  // follows layout reliably.
  window: {
    position: 'absolute',
    elevation: 8,
    shadowColor: '#000',
    shadowOpacity: 0.3,
    shadowRadius: 8,
    shadowOffset: { width: 0, height: 3 },
  },
  fill: { flex: 1, overflow: 'hidden' },
  pill: { flex: 1, flexDirection: 'row', alignItems: 'center', gap: 8, paddingLeft: 16, paddingRight: 12 },
  dot: { width: 8, height: 8, borderRadius: 4, backgroundColor: '#22c55e' },
  title: { flex: 1, fontSize: 14, fontWeight: '800' },
  time: { fontSize: 13, fontWeight: '700', fontVariant: ['tabular-nums'] },
  mic: { padding: 4 },
  micCard: { width: 28, height: 28, borderRadius: 14, alignItems: 'center', justifyContent: 'center', backgroundColor: 'rgba(0,0,0,0.55)' },
  cardBar: { position: 'absolute', left: 0, right: 0, bottom: 0, flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', padding: 6 },
  cardTime: { color: '#fff', fontSize: 12, fontWeight: '700', fontVariant: ['tabular-nums'], textShadowColor: 'rgba(0,0,0,0.6)', textShadowRadius: 3 },
});
