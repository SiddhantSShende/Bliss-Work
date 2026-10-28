import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { ActivityIndicator, Animated, BackHandler, Easing, KeyboardAvoidingView, Linking, Pressable, StyleSheet, Text, useWindowDimensions, View } from 'react-native';
import { LinearGradient } from 'expo-linear-gradient';
import { SafeAreaProvider, useSafeAreaInsets } from 'react-native-safe-area-context';
import { QueryClientProvider } from '@tanstack/react-query';
import { RuntimeProvider } from '@taskboard/app/lib/runtime';
import { refreshSession } from '@taskboard/app/lib/refresh';
import { useSession } from '@taskboard/app/store/session';
import { config, queryClient } from '../context/appRuntime';
import { Button } from '../components/Button';
import { GlassSurface } from '../components/glass/GlassSurface';
import { withAlpha } from '../lib/color';
import { ErrorBoundary } from '../components/ErrorBoundary';
import { spacing, type ThemeColors } from '../constants/theme';
import { ThemeProvider, useAppTheme, useThemeColors } from '../theme/ThemeProvider';
import { QuickChannelScreen } from './QuickChannelScreen';
import { QuickChatScreen } from './QuickChatScreen';
import { QuickPresentation } from './QuickShell';
import { QuickTabs } from './QuickTabs';
import { QuickTaskScreen } from './QuickTaskScreen';
import { finishAndRemoveQuickActionTask } from './quickActionTask';
import type { QuickMode } from './quickLinks';

/**
 * The React root of the Android launcher quick actions — rendered ONLY by QuickActionActivity
 * (registered as the `quick` component in index.js), never by MainActivity. It has no navigator,
 * tabs, calls, push registration or sockets: just the providers the three flows need, over the SAME
 * QueryClient / session store / ApiClient config as the normal app (context/appRuntime), so the
 * signed-in user, token refresh and every API call are the app's own.
 *
 * Presented as a floating glass card over the launcher: the Chats/Channel/Task tabs, the message box and the list, with no header or intermediate screen. Ending the flow (Done, close, tap outside, Back)
 * removes the activity's whole task, which was never in Recent Apps to begin with.
 */
export function QuickRoot({ mode }: { mode?: string }) {
  return (
    <SafeAreaProvider>
      <ErrorBoundary>
        <ThemeProvider>
          <QueryClientProvider client={queryClient}>
            <RuntimeProvider config={config}>
              <QuickPresentation.Provider value="sheet">
                <QuickSheet mode={normalizeMode(mode)} />
              </QuickPresentation.Provider>
            </RuntimeProvider>
          </QueryClientProvider>
        </ThemeProvider>
      </ErrorBoundary>
    </SafeAreaProvider>
  );
}

function normalizeMode(mode: string | undefined): QuickMode {
  return mode === 'channel' || mode === 'task' ? mode : 'chat';
}

function finish() {
  // finishAndRemoveTask via the native module; exitApp (plain finish) only if that is unavailable.
  if (!finishAndRemoveQuickActionTask()) BackHandler.exitApp();
}

/** How long the card takes to appear and to leave. Short: it is a shortcut, not a transition to watch. */
const APPEAR_MS = 220;
const LEAVE_MS = 150;

/**
 * The card's entrance (fade + a small scale-up and rise) and its exit. `dismiss` plays the exit and THEN ends the
 * activity; a second call while it is leaving is ignored. A timer ends the activity even if the animation never
 * reports back (the window going away mid-animation), so closing can never hang.
 */
function useCardMotion() {
  const appear = useRef(new Animated.Value(0)).current;
  const leaving = useRef(false);
  useEffect(() => {
    Animated.timing(appear, { toValue: 1, duration: APPEAR_MS, easing: Easing.out(Easing.cubic), useNativeDriver: true }).start();
  }, [appear]);
  const dismiss = useCallback(() => {
    if (leaving.current) return;
    leaving.current = true;
    let ended = false;
    const end = () => {
      if (ended) return;
      ended = true;
      finish();
    };
    setTimeout(end, LEAVE_MS + 200);
    Animated.timing(appear, { toValue: 0, duration: LEAVE_MS, easing: Easing.in(Easing.quad), useNativeDriver: true }).start(end);
  }, [appear]);
  const cardMotion = {
    opacity: appear,
    transform: [
      { translateY: appear.interpolate({ inputRange: [0, 1], outputRange: [14, 0] }) },
      { scale: appear.interpolate({ inputRange: [0, 1], outputRange: [0.94, 1] }) },
    ],
  };
  return { cardMotion, dismiss };
}

type Gate = 'checking' | 'ready' | 'failed';

/**
 * Is there a usable session? In a warm process the normal app already restored it, so nothing is
 * requested (no extra refresh -> no extra rotation of the refresh token). In a cold process this is
 * the same refresh-token restore the app's own SessionBootstrap performs, through the same
 * single-flight `refreshSession`. A failure here is NOT turned into a sign-out of the in-memory
 * store: it may be plain lack of network, and the normal app decides that for itself when opened.
 */
function useSessionGate(): { gate: Gate; retry: () => void } {
  const status = useSession((s) => s.status);
  const [attempt, setAttempt] = useState(0);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    if (useSession.getState().status !== 'loading') return;
    let alive = true;
    setFailed(false);
    void refreshSession(config.authBase, config.persistToken, config.getRefreshToken).then((s) => {
      if (alive && !s) setFailed(true);
    });
    return () => {
      alive = false;
    };
  }, [attempt]);

  const gate: Gate = status === 'authed' ? 'ready' : status === 'anon' || failed ? 'failed' : 'checking';
  return { gate, retry: () => setAttempt((n) => n + 1) };
}

function QuickSheet({ mode }: { mode: QuickMode }) {
  const colors = useThemeColors();
  const { isDark } = useAppTheme();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const insets = useSafeAreaInsets();
  const { width } = useWindowDimensions();
  const { gate, retry } = useSessionGate();
  const { cardMotion, dismiss } = useCardMotion();
  // The launcher shortcut picks the first tab; the tabs then switch between the same three flows. A flow is
  // mounted the first time it is shown and kept (hidden) afterwards, so a half-typed message or task survives
  // a trip to another tab.
  const [active, setActive] = useState<QuickMode>(mode);
  const [visited, setVisited] = useState<readonly QuickMode[]>([mode]);
  // The flow area fades in when the tab changes, so the switch is soft (the previous flow stays mounted, hidden).
  const bodyFade = useRef(new Animated.Value(1)).current;
  const choose = useCallback(
    (m: QuickMode) => {
      if (m !== active) {
        bodyFade.setValue(0);
        Animated.timing(bodyFade, { toValue: 1, duration: 180, easing: Easing.out(Easing.quad), useNativeDriver: true }).start();
      }
      setActive(m);
      setVisited((v) => (v.includes(m) ? v : [...v, m]));
    },
    [active, bodyFade],
  );

  useEffect(() => {
    const sub = BackHandler.addEventListener('hardwareBackPress', () => {
      dismiss();
      return true;
    });
    return () => sub.remove();
  }, [dismiss]);

  const openApp = useCallback(() => {
    // The one place the normal app is opened — only because the user chose to sign in again.
    void Linking.openURL('blisswork://').finally(finish);
  }, []);

  return (
    <KeyboardAvoidingView style={styles.root} behavior="padding">
      <Pressable style={StyleSheet.absoluteFill} onPress={dismiss} accessibilityLabel="Close" />
      <Animated.View style={[styles.cardWrap, cardMotion, { marginTop: insets.top + spacing.lg, marginBottom: Math.max(insets.bottom, 0), maxWidth: Math.min(width - 2 * CARD_SIDE, CARD_MAX_WIDTH) }]}>
        {/* Points back at the launcher icon the card came from. Drawn outside the card so the card's rounded clip never cuts it. */}
        <View pointerEvents="none" style={styles.notchClip}>
          <View style={styles.notch} />
        </View>
        <View pointerEvents="none" style={styles.halo} />
        <GlassSurface variant="modal" borderRadius={CARD_RADIUS} blur={false} style={styles.card}>
          {/* Depth: a teal wash from the top-left, deepening to near-black at the bottom (dark themes only). */}
          <LinearGradient
            pointerEvents="none"
            colors={
              isDark
                ? [withAlpha(colors.accentSecondary, 0.18), 'rgba(0,0,0,0)', 'rgba(0,0,0,0.32)']
                : [withAlpha(colors.accentSecondary, 0.14), 'rgba(255,255,255,0)', 'rgba(255,255,255,0)']
            }
            locations={[0, 0.5, 1]}
            start={{ x: 0.1, y: 0 }}
            end={{ x: 0.85, y: 1 }}
            style={StyleSheet.absoluteFill}
          />
          {gate === 'ready' ? (
            <>
              <View style={styles.tabs}>
                <QuickTabs mode={active} onChange={choose} />
              </View>
              <Animated.View style={[styles.body, { opacity: bodyFade }]}>
                {visited.map((m) => (
                  <View key={m} style={m === active ? styles.shown : styles.hidden}>
                    {m === 'channel' ? <QuickChannelScreen onDone={dismiss} /> : m === 'task' ? <QuickTaskScreen onDone={dismiss} /> : <QuickChatScreen onDone={dismiss} />}
                  </View>
                ))}
              </Animated.View>
            </>
          ) : gate === 'checking' ? (
            <View style={styles.center}>
              <ActivityIndicator color={colors.accent} size="large" />
            </View>
          ) : (
            <View style={styles.center}>
              <Text style={styles.title}>Session unavailable</Text>
              <Text style={styles.body2}>BlissWork could not confirm you are signed in. Check your internet connection and retry, or open BlissWork to sign in again.</Text>
              <View style={styles.actions}>
                <Button title="Retry" variant="ghost" onPress={retry} style={styles.half} />
                <Button title="Open BlissWork" onPress={openApp} style={styles.half} />
              </View>
            </View>
          )}
        </GlassSurface>
      </Animated.View>
    </KeyboardAvoidingView>
  );
}

/** Space left and right of the card, enough for the notch to show. */
export const CARD_SIDE = 16;
/** A wide screen (tablet, foldable) keeps a phone-sized card instead of stretching it. */
export const CARD_MAX_WIDTH = 440;
/** Compact: tall enough for the tabs, the message box and a few rows, never the whole screen. */
export const CARD_MAX_HEIGHT = 540;
const CARD_RADIUS = 30;
const NOTCH = 14;

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    // The scrim is the activity window's own background (Theme.App.QuickAction), so it is on screen
    // before JS is ready; this root stays transparent.
    root: { flex: 1, justifyContent: 'flex-end', alignItems: 'center' },
    cardWrap: {
      flex: 1,
      width: '100%',
      maxHeight: CARD_MAX_HEIGHT,
      // A restrained emerald glow around the card.
      shadowColor: colors.accentSecondary,
      shadowOpacity: 0.35,
      shadowRadius: 22,
      shadowOffset: { width: 0, height: 0 },
      elevation: 14,
    },
    halo: { position: 'absolute', top: -3, left: -3, right: -3, bottom: -3, borderRadius: CARD_RADIUS + 3, borderWidth: 3, borderColor: withAlpha(colors.accentSecondary, 0.1) },
    card: { flex: 1, borderColor: withAlpha(colors.accentSecondary, 0.42), borderWidth: 1 },
    notchClip: { position: 'absolute', left: -(NOTCH / 2 + 2), top: 46, width: NOTCH / 2 + 2, height: NOTCH * 1.6, overflow: 'hidden', zIndex: 2 },
    notch: {
      position: 'absolute',
      left: 2,
      top: (NOTCH * 1.6 - NOTCH) / 2,
      width: NOTCH,
      height: NOTCH,
      transform: [{ rotate: '45deg' }],
      backgroundColor: colors.modal,
      borderLeftWidth: 1,
      borderBottomWidth: 1,
      borderColor: withAlpha(colors.accentSecondary, 0.42),
    },
    tabs: { paddingHorizontal: 16, paddingTop: 16, paddingBottom: 4 },
    body: { flex: 1 },
    shown: { flex: 1 },
    hidden: { display: 'none' },
    center: { flex: 1, alignItems: 'center', justifyContent: 'center', gap: spacing.md, padding: spacing.xl },
    title: { fontSize: 18, fontWeight: '700', color: colors.fg },
    body2: { fontSize: 14, color: colors.muted, textAlign: 'center' },
    actions: { flexDirection: 'row', gap: spacing.sm, alignSelf: 'stretch' },
    half: { flex: 1 },
  });
}
