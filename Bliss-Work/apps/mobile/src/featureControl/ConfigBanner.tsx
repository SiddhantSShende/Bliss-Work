import { useMemo, useState } from 'react';
import { Linking, Pressable, StyleSheet, Text, View } from 'react-native';
import { pickText } from '@taskboard/app/lib/featureControl/effective';
import { spacing, type ThemeColors } from '../constants/theme';
import { useThemeColors } from '../theme/ThemeProvider';
import { useUpdates } from '../updates/updatesContext';
import { useMobileFeatureControl } from './context';
import { OTA_STRINGS as S } from './strings';

// Dismissals last for this app session and are keyed to the notice id / recommended version, so a NEW notice or release shows again.
const dismissedKeys = new Set<string>();

type Item = { key: string; tone: 'info' | 'warning'; label?: string; text: string; action?: { label: string; onPress: () => void }; dismiss?: () => void };

/**
 * One strip for: (1) the operator's announcement, (2) "a newer store version is available", (3) "an OTA update is ready".
 * All text is rendered as plain Text (never as markup); the server also refuses markup characters in notices.
 */
export function ConfigBanner() {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const { notice, version } = useMobileFeatureControl();
  const { state, apply, dismissBusyNotice } = useUpdates();
  const [, bump] = useState(0);
  const dismiss = (key: string) => () => {
    dismissedKeys.add(key);
    bump((n) => n + 1);
  };

  const items: Item[] = [];
  if (notice) {
    const text = pickText(notice.text, 'en');
    const key = `n:${notice.id}`;
    if (text && !dismissedKeys.has(key)) items.push({ key, tone: notice.severity, label: S.noticeLabel, text, dismiss: dismiss(key) });
  }
  if (version.state === 'update_available') {
    const key = `v:${version.policy?.recommended ?? version.policy?.minimum ?? ''}`;
    const url = version.policy?.storeUrl && /^https:\/\//i.test(version.policy.storeUrl) ? version.policy.storeUrl : null;
    if (!dismissedKeys.has(key)) {
      items.push({
        key,
        tone: 'info',
        text: pickText(version.policy?.message, 'en') ?? S.updateAvailable,
        action: url ? { label: S.openStore, onPress: () => void Linking.openURL(url).catch(() => undefined) } : undefined,
        dismiss: dismiss(key),
      });
    }
  }
  if (state.status === 'ready') {
    items.push({
      key: 'ota-ready',
      tone: 'info',
      label: state.rollback ? S.otaReadyRollback : S.otaReadyTitle,
      text: state.blockedByBusy ? S.otaBusy : S.otaReadyHint,
      action: { label: S.otaRestart, onPress: () => void apply() },
      dismiss: () => {
        dismissBusyNotice();
        dismissedKeys.add('ota-ready');
        bump((n) => n + 1);
      },
    });
  }
  const shown = items.filter((i) => i.key !== 'ota-ready' || !dismissedKeys.has('ota-ready'));
  if (shown.length === 0) return null;
  return (
    <View testID="config-banner">
      {shown.map((it) => (
        <View key={it.key} style={[styles.row, it.tone === 'warning' && styles.warning]} accessibilityRole="alert" accessibilityLiveRegion="polite">
          <Text style={styles.text}>
            {it.label ? <Text style={styles.label}>{it.label}: </Text> : null}
            {it.text}
          </Text>
          <View style={styles.actions}>
            {it.action ? (
              <Pressable onPress={it.action.onPress} style={styles.btn} accessibilityRole="button" accessibilityLabel={it.action.label}>
                <Text style={styles.btnText}>{it.action.label}</Text>
              </Pressable>
            ) : null}
            {it.dismiss ? (
              <Pressable onPress={it.dismiss} style={styles.btn} accessibilityRole="button" accessibilityLabel={it.key === 'ota-ready' ? S.otaLater : S.dismiss}>
                <Text style={styles.btnText}>{it.key === 'ota-ready' ? S.otaLater : S.dismiss}</Text>
              </Pressable>
            ) : null}
          </View>
        </View>
      ))}
    </View>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    row: { backgroundColor: colors.surface2, borderRadius: 12, paddingVertical: spacing.sm, paddingHorizontal: spacing.md, marginBottom: spacing.sm, gap: spacing.xs },
    warning: { borderWidth: 1, borderColor: colors.accent },
    text: { fontSize: 13, color: colors.fg },
    label: { fontWeight: '700' },
    actions: { flexDirection: 'row', gap: spacing.sm, justifyContent: 'flex-end' },
    btn: { minHeight: 44, minWidth: 44, paddingHorizontal: spacing.sm, alignItems: 'center', justifyContent: 'center' },
    btnText: { color: colors.accent, fontWeight: '700', fontSize: 13 },
  });
}
