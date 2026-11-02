import { memo } from 'react';
import { PhoneOff, type LucideIcon } from 'lucide-react-native';
import { Pressable, StyleSheet, Text, View } from 'react-native';

/** Button sizes: every touch target is at least 48 dp (the control itself, or its hit slop). */
export const CONTROL_SIZE = 56;
export const END_SIZE = 68;
/** Width of a labelled control's column: five of them (the most the panel ever holds) fit a 360 dp phone in ONE row. */
const CELL_WIDTH = 64;

/**
 * One round call control on the dark call screen. "Active" means the control is currently changing the call
 * (muted, camera on, speaker on, sharing): it is drawn filled white with a dark icon, so the state is readable
 * at a glance and by TalkBack (`selected`), never only by colour tint.
 */
export const CallButton = memo(function CallButtonImpl({
  icon: Icon,
  label,
  active = false,
  onPress,
  size = CONTROL_SIZE,
  showLabel = true,
}: {
  icon: LucideIcon;
  label: string;
  active?: boolean;
  onPress: () => void;
  size?: number;
  showLabel?: boolean;
}) {
  const slop = Math.max(0, Math.ceil((48 - size) / 2));
  return (
    <View style={[styles.cell, { width: showLabel ? Math.max(size, CELL_WIDTH) : size }]}>
      <Pressable
        onPress={onPress}
        hitSlop={slop + 4}
        accessibilityRole="button"
        accessibilityLabel={label}
        accessibilityState={{ selected: active }}
        style={({ pressed }) => [
          styles.round,
          { width: size, height: size, borderRadius: size / 2 },
          active ? styles.on : styles.off,
          pressed && styles.pressed,
        ]}
      >
        <Icon size={Math.round(size * 0.42)} color={active ? '#111827' : '#ffffff'} />
      </Pressable>
      {showLabel ? (
        <Text style={styles.label} numberOfLines={1}>
          {label}
        </Text>
      ) : null}
    </View>
  );
});

/** Hang up. Larger than the other controls, solid red and set apart from them, so it is never hit by accident. */
export const EndCallButton = memo(function EndCallButtonImpl({ onPress, label = 'End call', size = END_SIZE }: { onPress: () => void; label?: string; size?: number }) {
  return (
    <Pressable
      onPress={onPress}
      hitSlop={6}
      accessibilityRole="button"
      accessibilityLabel={label}
      style={({ pressed }) => [styles.round, styles.end, { width: size, height: size, borderRadius: size / 2 }, pressed && styles.pressed]}
    >
      <PhoneOff size={Math.round(size * 0.4)} color="#ffffff" />
    </Pressable>
  );
});

const styles = StyleSheet.create({
  cell: { alignItems: 'center', gap: 6 },
  round: { alignItems: 'center', justifyContent: 'center' },
  on: { backgroundColor: '#ffffff' },
  off: { backgroundColor: 'rgba(255,255,255,0.16)', borderWidth: StyleSheet.hairlineWidth * 2, borderColor: 'rgba(255,255,255,0.22)' },
  end: { backgroundColor: '#ef4444' },
  pressed: { opacity: 0.78 },
  label: { color: 'rgba(255,255,255,0.88)', fontSize: 12, fontWeight: '600', textAlign: 'center', alignSelf: 'stretch' },
});
