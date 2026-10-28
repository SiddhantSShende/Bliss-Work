import { useCallback, useEffect, useMemo, useState, type ReactNode } from 'react';
import { AccessibilityInfo, Pressable, StyleSheet, Text, View, useWindowDimensions } from 'react-native';
import { LinearGradient } from 'expo-linear-gradient';
import { RTCView } from '@livekit/react-native-webrtc';
import {
  ChevronDown,
  Mic,
  MicOff,
  RefreshCw,
  ScreenShare,
  ScreenShareOff,
  SwitchCamera,
  Video as VideoIcon,
  VideoOff,
  Volume2,
  VolumeX,
  type LucideIcon,
} from 'lucide-react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { Avatar } from '../components/Avatar';
import { Logo } from '../components/Logo';
import { useMeetingSkin } from '../meetings/skin';
import {
  callStatusText,
  CONTROLS_HIDE_MS,
  controlsFor,
  isVideoContext,
  isVideoLayout,
  previewBounds,
  SELF_PREVIEW,
  SELF_PREVIEW_LANDSCAPE,
  selfViewState,
  showsDuration,
  type ControlId,
} from './callUi';
import type { CallSnapshot } from './callController';
import { CallButton, CONTROL_SIZE, END_SIZE, EndCallButton } from './CallButton';
import { FloatingTile } from './FloatingTile';

/** What the buttons do. Every one is the call controller's own method — this screen holds no call state of its own. */
export interface DirectCallActions {
  toggleMic(): void;
  toggleCam(): void;
  switchCamera(): void;
  toggleSpeaker(): void;
  toggleScreenShare(): void;
  hangup(): void;
  retry(): void;
  minimize(): void;
}

interface Props {
  s: CallSnapshot;
  peer: { name: string; avatarUrl?: string | null };
  elapsed: string;
  canShareScreen: boolean;
  actions: DirectCallActions;
  /** The "Add member" button, drawn in the top bar. */
  addButton?: ReactNode;
  /** Result of the last Add member attempt. */
  notice?: ReactNode;
  /** A small line under the status, e.g. "Getting the call ready…". */
  hint?: string;
}

const TOP_BAR = 56;
const TOP_BAR_COMPACT = 48;
/** Panel heights WITHOUT the bottom inset: padding + control row (+ label) + gap + end button + padding. */
const PANEL = 16 + CONTROL_SIZE + 22 + 16 + END_SIZE + 16;
const PANEL_COMPACT = 16 + END_SIZE + 16;

const ICONS: Record<ControlId, (active: boolean) => LucideIcon> = {
  speaker: (on) => (on ? Volume2 : VolumeX),
  camera: (on) => (on ? VideoIcon : VideoOff),
  mute: (muted) => (muted ? MicOff : Mic),
  flip: () => SwitchCamera,
  share: (on) => (on ? ScreenShareOff : ScreenShare),
};

function useScreenReader(): boolean {
  const [on, setOn] = useState(false);
  useEffect(() => {
    let alive = true;
    void AccessibilityInfo.isScreenReaderEnabled().then((v) => alive && setOn(v));
    const sub = AccessibilityInfo.addEventListener('screenReaderChanged', setOn);
    return () => {
      alive = false;
      sub.remove();
    };
  }, []);
  return on;
}

/**
 * The 1:1 voice / video call screen — a dark, BlissWork-branded surface in the manner of the call apps people know:
 *  - voice: the person's photo and name centred, the status or running time under it, controls in a panel at the
 *    bottom with End set apart, larger and red;
 *  - video: their video fills the screen with a subtle name / time overlay, your own camera is a small card you can
 *    drag anywhere clear of the controls, and a tap on the picture hides or shows the overlays.
 * It is only a view: every button calls the existing call controller, and nothing here starts, restarts or owns the
 * call, so switching between this screen, the minimized window and back never creates a second session.
 */
export function DirectCallScreen({ s, peer, elapsed, canShareScreen, actions, addButton, notice, hint }: Props) {
  const skin = useMeetingSkin();
  const insets = useSafeAreaInsets();
  const screen = useWindowDimensions();
  const screenReader = useScreenReader();
  const [overlaysShown, setOverlaysShown] = useState(true);
  // Your own view enlarged to the full screen, with the other person in the small tile (tap the tile to go back).
  const [selfFull, setSelfFull] = useState(false);
  // Bumped by every touch on a control or the tile, so the auto-hide timer restarts instead of firing mid-use.
  const [touchStamp, setTouchStamp] = useState(0);
  const touch = useCallback(() => setTouchStamp((n) => n + 1), []);

  const compact = screen.height < 480; // a phone held sideways
  const dead = s.phase === 'ended' || s.phase === 'rejected' || s.phase === 'failed';
  const live = showsDuration(s.phase);
  const connectedish = live || s.phase === 'outgoing' || s.phase === 'connecting';
  const video = isVideoLayout({
    peerCamOn: s.peerCamOn,
    peerSharing: s.peerSharing,
    peerVideoFlowing: s.peerVideoFlowing,
    hasRemoteStream: !!s.remoteStream,
    phase: s.phase,
  });
  const self = selfViewState({ phase: s.phase, media: s.media, camOn: s.camOn, hasLocalStream: !!s.localStream });
  // Swapping only makes sense while there is a live picture of you to enlarge.
  const selfBig = selfFull && self === 'live';
  const immersive = video || selfBig;
  const videoCall = isVideoContext(s);
  // Over a picture the overlays can be tucked away (and hide on their own); they always show for a finished call
  // and for a screen reader.
  const overlays = !immersive || overlaysShown || dead || screenReader;

  // Leaving the enlarged view when it no longer applies (camera switched off, call over) must not strand the screen.
  useEffect(() => {
    if (selfFull && self !== 'live') setSelfFull(false);
  }, [selfFull, self]);

  // A new picture (their video appeared, you enlarged yourself, it went away) starts with the controls showing.
  useEffect(() => {
    setOverlaysShown(true);
  }, [immersive]);

  // Auto-hide: a few seconds after the last touch the controls get out of the way of the picture.
  useEffect(() => {
    if (!immersive || !overlaysShown || dead || screenReader) return;
    const t = setTimeout(() => setOverlaysShown(false), CONTROLS_HIDE_MS);
    return () => clearTimeout(t);
  }, [immersive, overlaysShown, dead, screenReader, touchStamp]);

  const topBar = compact ? TOP_BAR_COMPACT : TOP_BAR;
  const panel = compact ? PANEL_COMPACT : PANEL;
  const status = callStatusText(s, elapsed);
  const tileSize = compact ? SELF_PREVIEW_LANDSCAPE : SELF_PREVIEW;
  // The tile shows the other person while you are enlarged; otherwise you (live, or a camera-off placeholder).
  const showTile = selfBig ? true : self !== 'none';

  const bounds = useMemo(
    () => previewBounds(screen, insets, { topBar: overlays ? topBar : 0, bottomPanel: overlays ? panel : 0, sidePanel: 0 }),
    [screen, insets, overlays, topBar, panel],
  );

  const controls = controlsFor(s, { canShareScreen }).filter((c) => !(immersive && c.id === 'flip'));
  const onControl: Record<ControlId, () => void> = {
    speaker: actions.toggleSpeaker,
    camera: actions.toggleCam,
    mute: actions.toggleMic,
    flip: actions.switchCamera,
    share: actions.toggleScreenShare,
  };
  // Every button press also counts as a touch for the auto-hide timer.
  const press = (fn: () => void) => () => {
    touch();
    fn();
  };

  // The remote picture stays mounted whenever one could appear, and is covered (not torn down) while it is not
  // live — switching the camera off and on again never destroys and rebuilds the renderer.
  const remoteMounted = !!s.remoteStream && live && videoCall && !selfBig;
  const localLive = self === 'live';

  return (
    <View style={styles.fill}>
      {remoteMounted ? (
        <RTCView
          streamURL={s.remoteStream!.toURL()}
          style={[StyleSheet.absoluteFill, s.peerSharing ? styles.black : null]}
          // A shared screen is read, not looked at: fit the WHOLE screen. A camera fills the screen (never mirrored).
          objectFit={s.peerSharing ? 'contain' : 'cover'}
        />
      ) : null}
      {/* Cover: the branded background shows whenever the other person's picture is not live, so a stalled or
          switched-off camera never leaves its last frame on screen. */}
      {!video || selfBig ? <LinearGradient colors={[...skin.gradient]} style={StyleSheet.absoluteFill} pointerEvents="none" /> : null}

      {selfBig ? (
        <RTCView key={s.camEpoch} streamURL={s.localStream!.toURL()} style={StyleSheet.absoluteFill} objectFit="cover" mirror={s.camMirror} />
      ) : null}

      {immersive ? (
        <>
          {/* Taps on the picture show / hide the overlays; the picture itself is not a control. */}
          <Pressable
            style={StyleSheet.absoluteFill}
            onPress={() => {
              touch();
              setOverlaysShown((v) => !v);
            }}
            accessible={false}
            importantForAccessibility="no"
          />
          {overlays ? (
            <>
              <LinearGradient colors={['rgba(0,0,0,0.6)', 'transparent']} style={[styles.scrimTop, { height: insets.top + topBar + 56 }]} pointerEvents="none" />
              <LinearGradient colors={['transparent', 'rgba(0,0,0,0.65)']} style={[styles.scrimBottom, { height: insets.bottom + panel + 40 }]} pointerEvents="none" />
            </>
          ) : null}
        </>
      ) : null}

      {overlays ? (
        <View style={[styles.topBar, { paddingTop: insets.top + 6, height: insets.top + topBar }]} pointerEvents="box-none">
          <View style={styles.side}>
            {live ? (
              <Pressable
                onPress={press(actions.minimize)}
                hitSlop={8}
                accessibilityRole="button"
                accessibilityLabel="Minimize call"
                accessibilityHint="Keeps the call going in a small window you can move around"
                style={styles.iconBtn}
              >
                <ChevronDown size={24} color="#ffffff" />
              </Pressable>
            ) : null}
          </View>

          <View style={styles.topCenter} pointerEvents="none">
            {immersive ? (
              <>
                <View style={styles.nameRow}>
                  <Text style={styles.overName} numberOfLines={1}>
                    {selfBig ? 'You' : peer.name}
                  </Text>
                  {!s.micOn ? <MicOff size={14} color="#fca5a5" /> : null}
                </View>
                <Text style={styles.overStatus} numberOfLines={1} accessibilityLiveRegion={live ? 'none' : 'polite'}>
                  {s.peerSharing && !selfBig ? `${peer.name} is sharing their screen` : status}
                </Text>
                {s.peerSharing && !selfBig ? <Text style={styles.overStatus}>{status}</Text> : null}
              </>
            ) : (
              <View style={styles.brand}>
                <Logo size={20} />
                <Text style={styles.brandText}>BlissWork</Text>
              </View>
            )}
          </View>

          <View style={[styles.side, styles.sideRight]}>
            {immersive && s.camOn ? (
              <Pressable onPress={press(actions.switchCamera)} hitSlop={8} accessibilityRole="button" accessibilityLabel="Flip camera" style={styles.iconBtn}>
                <SwitchCamera size={22} color="#ffffff" />
              </Pressable>
            ) : null}
            {live ? addButton : null}
          </View>
        </View>
      ) : null}

      {!immersive ? (
        <View style={[styles.center, { paddingTop: insets.top + topBar, paddingBottom: (overlays ? panel : 0) + insets.bottom }]}>
          <View>
            <Avatar name={peer.name} src={peer.avatarUrl} size={compact ? 96 : 148} />
            {!s.micOn && live ? (
              <View style={styles.micBadge} accessible accessibilityLabel="Your microphone is off">
                <MicOff size={16} color="#ffffff" />
              </View>
            ) : null}
          </View>
          <Text style={[styles.name, compact && styles.nameCompact]} numberOfLines={2}>
            {peer.name}
          </Text>
          <Text style={[styles.status, s.phase === 'failed' && styles.statusBad]} accessibilityLiveRegion={live ? 'none' : 'polite'}>
            {status}
          </Text>
          {/* The other person's camera is off in a video call: say so, the call itself carries on. */}
          {live && videoCall && !s.peerSharing ? (
            <View style={styles.camOffTag} accessible accessibilityLabel={`${peer.name}'s camera is off`}>
              <VideoOff size={14} color="rgba(255,255,255,0.85)" />
              <Text style={styles.camOffText}>Camera off</Text>
            </View>
          ) : null}
          {hint ? <Text style={styles.hint}>{hint}</Text> : null}
          {notice}
        </View>
      ) : (
        <View style={[styles.noticeSlot, { top: insets.top + topBar + 8 }]} pointerEvents="box-none">
          {notice}
        </View>
      )}

      {showTile && connectedish ? (
        selfBig ? (
          <FloatingTile
            bounds={bounds}
            size={tileSize}
            onPress={() => setSelfFull(false)}
            onInteract={touch}
            accessibilityLabel={`${peer.name}. Tap to return to the normal view, drag to move.`}
          >
            {s.remoteStream && video ? (
              <RTCView streamURL={s.remoteStream.toURL()} style={StyleSheet.absoluteFill} objectFit={s.peerSharing ? 'contain' : 'cover'} zOrder={1} />
            ) : (
              <TilePlaceholder icon={VideoOff} label="Camera off" avatarName={peer.name} avatarUrl={peer.avatarUrl} />
            )}
          </FloatingTile>
        ) : (
          <FloatingTile
            bounds={bounds}
            size={tileSize}
            onPress={localLive ? () => setSelfFull(true) : undefined}
            onInteract={touch}
            accessibilityLabel={localLive ? 'Your camera. Tap to enlarge, drag to move.' : 'Your camera is off. Drag to move.'}
          >
            {localLive ? (
              <RTCView key={s.camEpoch} streamURL={s.localStream!.toURL()} style={StyleSheet.absoluteFill} objectFit="cover" mirror={s.camMirror} zOrder={1} />
            ) : (
              <TilePlaceholder icon={VideoOff} label="Camera off" />
            )}
          </FloatingTile>
        )
      ) : null}

      {overlays ? (
        <View
          style={[
            styles.panel,
            immersive && styles.panelOnVideo,
            { paddingBottom: insets.bottom + 16, minHeight: insets.bottom + panel },
          ]}
        >
          {s.sharing && !dead ? (
            <View style={styles.shareBanner} accessibilityLiveRegion="polite">
              <ScreenShare size={14} color="#ffffff" />
              <Text style={styles.shareBannerText}>You are sharing your screen</Text>
            </View>
          ) : null}

          {dead ? (
            <View style={styles.deadRow}>
              {s.phase === 'failed' ? <CallButton icon={RefreshCw} label="Retry" onPress={actions.retry} /> : null}
              <EndCallButton label={s.phase === 'failed' ? 'End call' : 'Close'} onPress={actions.hangup} />
            </View>
          ) : compact ? (
            // Held sideways there is no room for two rows: one compact row, icons only (labels stay as accessibility labels).
            <View style={styles.compactRow}>
              {controls.map((c) => (
                <CallButton key={c.id} icon={ICONS[c.id](c.active)} label={c.label} active={c.active} onPress={press(onControl[c.id])} size={48} showLabel={false} />
              ))}
              <EndCallButton onPress={actions.hangup} size={56} />
            </View>
          ) : (
            <>
              <View style={styles.row}>
                {controls.map((c) => (
                  <CallButton key={c.id} icon={ICONS[c.id](c.active)} label={c.label} active={c.active} onPress={press(onControl[c.id])} />
                ))}
              </View>
              <View style={styles.endRow}>
                <EndCallButton onPress={actions.hangup} />
              </View>
            </>
          )}
        </View>
      ) : null}
    </View>
  );
}

/** What a tile shows instead of a picture: the person's photo (or just an icon for you) with a "camera off" caption. */
function TilePlaceholder({ icon: Icon, label, avatarName, avatarUrl }: { icon: LucideIcon; label: string; avatarName?: string; avatarUrl?: string | null }) {
  return (
    <View style={styles.placeholder}>
      {avatarName ? <Avatar name={avatarName} src={avatarUrl} size={44} /> : null}
      <View style={styles.placeholderTag}>
        <Icon size={14} color="rgba(255,255,255,0.9)" />
        <Text style={styles.placeholderText} numberOfLines={1}>
          {label}
        </Text>
      </View>
    </View>
  );
}

const styles = StyleSheet.create({
  fill: { flex: 1, backgroundColor: '#05060d' },
  black: { backgroundColor: '#000000' },
  scrimTop: { position: 'absolute', top: 0, left: 0, right: 0 },
  scrimBottom: { position: 'absolute', bottom: 0, left: 0, right: 0 },
  topBar: { position: 'absolute', top: 0, left: 0, right: 0, flexDirection: 'row', alignItems: 'center', paddingHorizontal: 12 },
  side: { width: 96, flexDirection: 'row', alignItems: 'center' },
  sideRight: { justifyContent: 'flex-end', gap: 8 },
  topCenter: { flex: 1, alignItems: 'center', justifyContent: 'center' },
  iconBtn: { width: 44, height: 44, borderRadius: 22, alignItems: 'center', justifyContent: 'center', backgroundColor: 'rgba(255,255,255,0.14)' },
  brand: { flexDirection: 'row', alignItems: 'center', gap: 8 },
  brandText: { color: 'rgba(255,255,255,0.9)', fontSize: 14, fontWeight: '700', letterSpacing: 0.3 },
  nameRow: { flexDirection: 'row', alignItems: 'center', gap: 6 },
  overName: { color: '#ffffff', fontSize: 17, fontWeight: '800', textShadowColor: 'rgba(0,0,0,0.6)', textShadowRadius: 4 },
  overStatus: { color: 'rgba(255,255,255,0.85)', fontSize: 13, fontWeight: '600', fontVariant: ['tabular-nums'], textShadowColor: 'rgba(0,0,0,0.6)', textShadowRadius: 4 },
  center: { flex: 1, alignItems: 'center', justifyContent: 'center', gap: 8, paddingHorizontal: 24 },
  micBadge: { position: 'absolute', right: -2, bottom: -2, width: 34, height: 34, borderRadius: 17, alignItems: 'center', justifyContent: 'center', backgroundColor: '#ef4444', borderWidth: 3, borderColor: '#05060d' },
  name: { color: '#ffffff', fontSize: 28, fontWeight: '800', textAlign: 'center', marginTop: 16 },
  nameCompact: { fontSize: 22, marginTop: 8 },
  status: { color: 'rgba(255,255,255,0.78)', fontSize: 17, fontWeight: '600', textAlign: 'center', fontVariant: ['tabular-nums'] },
  statusBad: { color: '#fca5a5' },
  hint: { color: 'rgba(255,255,255,0.55)', fontSize: 12, textAlign: 'center' },
  camOffTag: { flexDirection: 'row', alignItems: 'center', gap: 6, marginTop: 4, paddingHorizontal: 10, paddingVertical: 4, borderRadius: 999, backgroundColor: 'rgba(255,255,255,0.12)' },
  camOffText: { color: 'rgba(255,255,255,0.85)', fontSize: 12, fontWeight: '600' },
  placeholder: { flex: 1, alignItems: 'center', justifyContent: 'center', gap: 8, backgroundColor: '#0b0d18' },
  placeholderTag: { flexDirection: 'row', alignItems: 'center', gap: 4, paddingHorizontal: 8 },
  placeholderText: { color: 'rgba(255,255,255,0.85)', fontSize: 11, fontWeight: '600' },
  noticeSlot: { position: 'absolute', left: 0, right: 0 },
  panel: {
    position: 'absolute',
    left: 0,
    right: 0,
    bottom: 0,
    paddingTop: 16,
    paddingHorizontal: 16,
    alignItems: 'center',
    justifyContent: 'center',
    borderTopLeftRadius: 28,
    borderTopRightRadius: 28,
    backgroundColor: 'rgba(8,10,20,0.82)',
  },
  panelOnVideo: { backgroundColor: 'rgba(8,10,20,0.5)' },
  // One row, never wrapped: the panel's height is what the self-preview keeps clear of (see PANEL).
  row: { flexDirection: 'row', justifyContent: 'space-evenly', alignSelf: 'stretch' },
  endRow: { marginTop: 16, alignItems: 'center' },
  compactRow: { flexDirection: 'row', alignItems: 'center', justifyContent: 'center', gap: 14 },
  deadRow: { flexDirection: 'row', alignItems: 'center', justifyContent: 'center', gap: 28 },
  shareBanner: { position: 'absolute', top: -34, alignSelf: 'center', flexDirection: 'row', alignItems: 'center', gap: 6, paddingHorizontal: 12, paddingVertical: 6, borderRadius: 999, backgroundColor: 'rgba(220,38,38,0.92)' },
  shareBannerText: { color: '#ffffff', fontSize: 13, fontWeight: '700' },
});
