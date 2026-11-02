import { useEffect, useRef, type ReactNode } from 'react';
import { Animated, I18nManager, PanResponder, StyleSheet, Vibration, View } from 'react-native';
import { CornerUpLeft } from 'lucide-react-native';
import { REPLY_TRIGGER_PX, rowOffset, shouldCaptureSwipe, shouldReply, swipeProgress, travel, type SwipeDirection } from '../lib/swipeReply';
import { useThemeColors } from '../theme/ThemeProvider';

interface SwipeToReplyProps {
  /** Off while selecting messages, and for rows that cannot be replied to (system lines, deleted messages). */
  enabled: boolean;
  onReply: () => void;
  children: ReactNode;
}

/**
 * Drag a message toward the end of the line (right, in LTR) to reply to it. A reply arrow fades and grows in
 * behind the row as it follows the finger; releasing past the threshold calls `onReply` (which opens the existing
 * reply composer on that message — it never sends anything), anything less springs back and does nothing.
 *
 * Built on React Native's own PanResponder + Animated, like SwipeToDelete: the project has no gesture-handler
 * and none is added. It claims a touch only for a clearly horizontal drag (see lib/swipeReply.ts), asked in the
 * bubbling phase — so a tap, a long press (reactions) and the list's vertical scroll keep working, and a bubble's
 * own Pressables (images, files) hand the gesture over when the finger moves sideways.
 */
export function SwipeToReply({ enabled, onReply, children }: SwipeToReplyProps) {
  const colors = useThemeColors();
  const dir: SwipeDirection = I18nManager.isRTL ? -1 : 1;
  const x = useRef(new Animated.Value(0)).current;
  const progress = useRef(new Animated.Value(0)).current;
  const crossed = useRef(false);
  // The PanResponder is created once, so it reads the latest props through refs.
  const enabledRef = useRef(enabled);
  enabledRef.current = enabled;
  const onReplyRef = useRef(onReply);
  onReplyRef.current = onReply;

  const springBack = () => {
    crossed.current = false;
    Animated.parallel([
      Animated.spring(x, { toValue: 0, useNativeDriver: true, bounciness: 0 }),
      Animated.timing(progress, { toValue: 0, duration: 120, useNativeDriver: true }),
    ]).start();
  };

  const pan = useRef(
    PanResponder.create({
      onStartShouldSetPanResponder: () => false,
      onMoveShouldSetPanResponder: (_e, g) => enabledRef.current && shouldCaptureSwipe(g.dx, g.dy, dir),
      // Once it is ours, keep it: the list must not take a swipe that has already started.
      onPanResponderTerminationRequest: () => false,
      onPanResponderMove: (_e, g) => {
        x.setValue(rowOffset(g.dx, dir) * dir);
        progress.setValue(swipeProgress(g.dx, dir));
        const past = travel(g.dx, dir) >= REPLY_TRIGGER_PX;
        if (past && !crossed.current) Vibration.vibrate(12); // one tick as it becomes "armed"
        crossed.current = past;
      },
      onPanResponderRelease: (_e, g) => {
        const fire = enabledRef.current && shouldReply(g.dx, dir);
        springBack();
        if (fire) onReplyRef.current();
      },
      // The system took the gesture: nothing replies.
      onPanResponderTerminate: springBack,
    }),
  ).current;

  useEffect(
    () => () => {
      x.stopAnimation();
      progress.stopAnimation();
    },
    [x, progress],
  );

  return (
    <View>
      <Animated.View
        pointerEvents="none"
        style={[
          styles.icon,
          dir === 1 ? styles.iconLeft : styles.iconRight,
          { opacity: progress, transform: [{ scale: progress.interpolate({ inputRange: [0, 1], outputRange: [0.5, 1] }) }] },
        ]}
      >
        <View style={[styles.iconChip, { backgroundColor: colors.accentSoft }]}>
          <CornerUpLeft size={16} color={colors.accent} />
        </View>
      </Animated.View>
      <Animated.View style={{ transform: [{ translateX: x }] }} {...pan.panHandlers}>
        {children}
      </Animated.View>
    </View>
  );
}

const styles = StyleSheet.create({
  icon: { position: 'absolute', top: 0, bottom: 0, justifyContent: 'center' },
  iconLeft: { left: 14 },
  iconRight: { right: 14 },
  iconChip: { width: 30, height: 30, borderRadius: 15, alignItems: 'center', justifyContent: 'center' },
});
