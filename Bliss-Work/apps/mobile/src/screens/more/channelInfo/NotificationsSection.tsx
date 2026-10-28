import { useMemo } from 'react';
import { Bell, BellOff } from 'lucide-react-native';
import { StyleSheet, Switch, Text, View } from 'react-native';
import { useMutedConversations } from '../../../hooks/useMutedConversations';
import { spacing, type ThemeColors } from '../../../constants/theme';
import { useThemeColors } from '../../../theme/ThemeProvider';
import { Section } from './Section';

/**
 * Per-channel notification switch. It is the SAME state as the conversation header's "Mute
 * notifications" (lib/mutedConversations): the switch shows what is actually saved, survives
 * reopening the screen and restarting the app, and is what the notification code consults before it
 * raises an alert for this channel.
 *
 * Honest scope: BlissWork has no server-side mute preference, so this is saved on THIS device only
 * (said in the caption) — it does not follow the user to another phone, and it governs the alerts this
 * app raises, not pushes the server may send while the app is closed.
 */
export function NotificationsSection({ channelId }: { channelId: string }) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const { isMuted, toggle } = useMutedConversations();
  const muted = isMuted(channelId);
  const Icon = muted ? BellOff : Bell;

  return (
    <Section title="Notifications">
      <View style={styles.row}>
        <View style={styles.icon}>
          <Icon size={18} color={colors.accent} />
        </View>
        <View style={styles.text}>
          <Text style={styles.title}>Channel notifications</Text>
          <Text style={styles.caption}>{muted ? 'Muted — no alerts for this channel on this device.' : 'On — new messages alert you on this device.'}</Text>
        </View>
        <Switch
          value={!muted}
          onValueChange={() => toggle(channelId)}
          trackColor={{ false: colors.border, true: colors.accent }}
          thumbColor="#FFFFFF"
          accessibilityLabel="Channel notifications"
          accessibilityHint={muted ? 'Turn on notifications for this channel' : 'Mute this channel'}
        />
      </View>
    </Section>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    row: { flexDirection: 'row', alignItems: 'center', gap: spacing.md },
    icon: { width: 36, height: 36, borderRadius: 18, backgroundColor: colors.accentSoft, alignItems: 'center', justifyContent: 'center' },
    text: { flex: 1, gap: 2 },
    title: { fontSize: 15, fontWeight: '600', color: colors.fg },
    caption: { fontSize: 12, color: colors.muted },
  });
}
