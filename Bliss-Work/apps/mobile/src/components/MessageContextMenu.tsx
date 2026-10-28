import { useEffect, useId, useMemo, useRef, useState, type ReactNode } from 'react';
import { Animated, BackHandler, Platform, Pressable, StyleSheet, Text, useWindowDimensions, View } from 'react-native';
import { BlurView } from 'expo-blur';
import { Plus, X } from 'lucide-react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { QUICK_REACTIONS, type MessageAction } from '../screens/chats/MessageActionSheet';
import { computeMenuLayout, type Rect } from '../lib/messageMenuLayout';
import { radius, spacing, type ThemeColors } from '../constants/theme';
import { useAppTheme } from '../theme/ThemeProvider';
import { GlassSurface } from './glass/GlassSurface';
import { useGlass } from './glass/GlassProvider';

/** Measured sizes: the layout needs them before anything is drawn, so they are fixed, not discovered. */
const REACTION_SIZE = 44;
const BAR_PADDING = 8;
const BAR_HEIGHT = REACTION_SIZE + BAR_PADDING * 2;
const BAR_WIDTH = (QUICK_REACTIONS.length + 1) * REACTION_SIZE + BAR_PADDING * 2;
const ITEM_HEIGHT = 46;
const MENU_PADDING = 4;
const MENU_WIDTH = 232;

export const menuHeightFor = (rows: number) => rows * ITEM_HEIGHT + MENU_PADDING * 2;

interface Props {
  visible: boolean;
  /** The pressed message, measured in window coordinates. */
  anchor: Rect | null;
  /** The pressed message is the signed-in user's own (right-aligned). */
  mine: boolean;
  /** Draws a copy of the pressed message — the popup lifts it above a blurred, dimmed screen. */
  renderMessage: () => ReactNode;
  /** Show the reaction bar (default). Off for a deleted message, which cannot be reacted to. */
  showReactions?: boolean;
  /** Emoji the signed-in user has already put on this message (shown selected; tapping again removes it). */
  activeEmojis: readonly string[];
  onReact: (emoji: string) => void;
  onOpenPicker: () => void;
  actions: readonly MessageAction[];
  onClose: () => void;
}

const ENTER_MS = 140;
const EXIT_MS = 100;

/**
 * The WhatsApp-style long-press popup: the screen behind blurs and dims, the pressed message is lifted above
 * it, a reaction bar sits directly above that message and the action list (ending in Cancel) directly below it.
 * Everything is kept inside the safe screen area (lib/messageMenuLayout) — the group slides down for a message
 * at the very top, up for one at the bottom, and a message taller than the screen is clipped.
 *
 * It renders into GlassProvider's overlay layer (not an RN Modal), above the message list and its keyboard, and
 * on Android that is what lets the real app behind it be blurred. Tapping anywhere outside, or Android back,
 * closes it. It is fed one message snapshot, so a list re-render underneath cannot leave it on the wrong message.
 */
export function MessageContextMenu(props: Props) {
  const glass = useGlass();
  const id = useId();
  const progress = useRef(new Animated.Value(0)).current;
  const [mounted, setMounted] = useState(props.visible);

  useEffect(() => {
    if (props.visible) {
      setMounted(true);
      Animated.timing(progress, { toValue: 1, duration: ENTER_MS, useNativeDriver: true }).start();
      return;
    }
    Animated.timing(progress, { toValue: 0, duration: EXIT_MS, useNativeDriver: true }).start(({ finished }) => {
      if (finished) setMounted(false);
    });
  }, [props.visible, progress]);

  useEffect(() => {
    if (!props.visible) return;
    const sub = BackHandler.addEventListener('hardwareBackPress', () => {
      props.onClose();
      return true;
    });
    return () => sub.remove();
  }, [props.visible, props.onClose, props]);

  useEffect(() => {
    if (!glass) return;
    if (mounted && props.anchor) glass.setLayer(id, <ContextMenuLayer {...props} progress={progress} />);
    else glass.removeLayer(id);
  });
  const removeLayer = glass?.removeLayer;
  useEffect(() => () => removeLayer?.(id), [removeLayer, id]);

  return null;
}

function ContextMenuLayer({ anchor, mine, renderMessage, showReactions = true, activeEmojis, onReact, onOpenPicker, actions, onClose, progress }: Props & { progress: Animated.Value }) {
  const { colors, isDark } = useAppTheme();
  const glass = useGlass();
  const insets = useSafeAreaInsets();
  const { width, height } = useWindowDimensions();
  const styles = useMemo(() => createStyles(colors), [colors]);

  const rows = actions.length + 1; // + Cancel
  const layout = useMemo(
    () =>
      computeMenuLayout({
        window: { width, height },
        insets: { top: insets.top, bottom: insets.bottom },
        anchor: anchor!,
        mine,
        bar: { width: showReactions ? BAR_WIDTH : 0, height: showReactions ? BAR_HEIGHT : 0 },
        menu: { width: MENU_WIDTH, height: menuHeightFor(rows) },
      }),
    [width, height, insets.top, insets.bottom, anchor, mine, rows, showReactions],
  );
  const run = (fn: () => void) => {
    fn();
    onClose();
  };

  return (
    <View style={StyleSheet.absoluteFill} accessibilityViewIsModal>
      <Animated.View style={[StyleSheet.absoluteFill, { opacity: progress }]}>
        <BlurView
          intensity={Platform.OS === 'ios' ? 40 : 55}
          tint={isDark ? 'dark' : 'light'}
          blurTarget={Platform.OS === 'android' ? glass?.targetRef : undefined}
          blurMethod="dimezisBlurView"
          style={StyleSheet.absoluteFill}
        />
        <View style={[StyleSheet.absoluteFill, { backgroundColor: isDark ? 'rgba(0,0,0,0.42)' : 'rgba(20,20,40,0.22)' }]} />
        {/* Tapping anywhere outside the popups dismisses. */}
        <Pressable style={StyleSheet.absoluteFill} onPress={onClose} accessibilityRole="button" accessibilityLabel="Close message menu" />
      </Animated.View>

      <Animated.View style={[StyleSheet.absoluteFill, { opacity: progress }]} pointerEvents="box-none">
        {/* The pressed message, lifted above the blur at (or near) where it was. */}
        <View pointerEvents="none" style={[styles.message, { top: layout.messageTop, maxHeight: layout.messageMaxHeight }]}>
          {renderMessage()}
        </View>

        {showReactions ? (
        <GlassSurface variant="modal" borderRadius={BAR_HEIGHT / 2} style={[styles.bar, { top: layout.bar.top, left: layout.bar.left, width: Math.min(BAR_WIDTH, width - 16), height: BAR_HEIGHT }]}>
          <View style={styles.barRow} accessibilityLabel="Reactions">
            {QUICK_REACTIONS.map((emoji) => {
              const on = activeEmojis.includes(emoji);
              return (
                <Pressable
                  key={emoji}
                  onPress={() => run(() => onReact(emoji))}
                  style={[styles.reaction, on && styles.reactionOn]}
                  accessibilityRole="button"
                  accessibilityLabel={`React ${emoji}`}
                  accessibilityState={{ selected: on }}
                >
                  <Text style={styles.reactionText}>{emoji}</Text>
                </Pressable>
              );
            })}
            <Pressable onPress={() => run(onOpenPicker)} style={[styles.reaction, styles.more]} accessibilityRole="button" accessibilityLabel="More reactions">
              <Plus size={20} color={colors.fg} />
            </Pressable>
          </View>
        </GlassSurface>
        ) : null}

        <GlassSurface variant="modal" borderRadius={18} style={[styles.menu, { top: layout.menu.top, left: layout.menu.left, width: Math.min(MENU_WIDTH, width - 16), height: menuHeightFor(rows) }]}>
          <View style={styles.menuBody} accessibilityLabel="Message actions">
            {actions.map((a, i) => {
              const Icon = a.icon;
              const color = a.danger ? colors.danger : colors.fg;
              return (
                <Pressable
                  key={a.key}
                  onPress={() => run(a.onPress)}
                  style={({ pressed }) => [styles.item, i > 0 && styles.itemDivider, pressed && styles.pressed]}
                  accessibilityRole="button"
                  accessibilityLabel={a.label}
                >
                  <Icon size={18} color={color} />
                  <Text style={[styles.itemText, { color }]} numberOfLines={1}>
                    {a.label}
                  </Text>
                </Pressable>
              );
            })}
            <Pressable onPress={onClose} style={({ pressed }) => [styles.item, styles.itemDivider, pressed && styles.pressed]} accessibilityRole="button" accessibilityLabel="Cancel">
              <X size={18} color={colors.muted} />
              <Text style={[styles.itemText, { color: colors.muted }]}>Cancel</Text>
            </Pressable>
          </View>
        </GlassSurface>
      </Animated.View>
    </View>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    message: { position: 'absolute', left: 0, right: 0, overflow: 'hidden' },
    bar: { position: 'absolute' },
    barRow: { flex: 1, flexDirection: 'row', alignItems: 'center', justifyContent: 'center', paddingHorizontal: BAR_PADDING },
    reaction: { width: REACTION_SIZE, height: REACTION_SIZE, borderRadius: radius.pill, alignItems: 'center', justifyContent: 'center' },
    reactionOn: { backgroundColor: colors.accentSoft },
    reactionText: { fontSize: 26 },
    more: { backgroundColor: colors.surface2 },
    menu: { position: 'absolute' },
    menuBody: { flex: 1, padding: MENU_PADDING },
    item: { height: ITEM_HEIGHT, flexDirection: 'row', alignItems: 'center', gap: spacing.md, paddingHorizontal: spacing.md },
    itemDivider: { borderTopWidth: StyleSheet.hairlineWidth, borderTopColor: colors.border },
    itemText: { flex: 1, fontSize: 15, fontWeight: '600' },
    pressed: { opacity: 0.6 },
  });
}
