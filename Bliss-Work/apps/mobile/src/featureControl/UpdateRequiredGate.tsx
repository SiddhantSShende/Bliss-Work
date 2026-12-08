import { useMemo, useState, type ReactNode } from 'react';
import { Linking, Platform, Pressable, StyleSheet, Text, View } from 'react-native';
import { DownloadCloud } from 'lucide-react-native';
import { useRuntime } from '@taskboard/app/lib/runtime';
import { pickText } from '@taskboard/app/lib/featureControl/effective';
import { spacing, type ThemeColors } from '../constants/theme';
import { useThemeColors } from '../theme/ThemeProvider';
import { signOut } from '../services/auth';
import { useMobileFeatureControl } from './context';
import { OTA_STRINGS as S } from './strings';

/**
 * Below the minimum supported native version / not on the accepted runtime list, with enforcement "restrict": replace the
 * signed-in app with store-update instructions. Anything else (ok, update available, UNKNOWN version or runtime, no
 * configuration, expired cache) renders the app — an unknown value never locks anyone out.
 *
 * Still possible: sign out and re-check. A new EAS update cannot fix this (a different runtime/native build is needed);
 * the store link is the operator-supplied, host-allow-listed URL from the policy. NOT a security boundary.
 */
export function UpdateRequiredGate({ children }: { children: ReactNode }) {
  const { version } = useMobileFeatureControl();
  if (version.state !== 'update_required') return <>{children}</>;
  return <UpdateRequired />;
}

function UpdateRequired() {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const { api } = useRuntime();
  const { version, appVersion, refresh, platform } = useMobileFeatureControl();
  const [checking, setChecking] = useState(false);
  const [stillOld, setStillOld] = useState(false);
  const serverMessage = pickText(version.policy?.message, 'en');
  const storeUrl = version.policy?.storeUrl && /^https:\/\//i.test(version.policy.storeUrl) ? version.policy.storeUrl : null;

  const check = async () => {
    setChecking(true);
    setStillOld(false);
    try {
      await refresh();
    } finally {
      setChecking(false);
      setStillOld(true); // still mounted after the refresh => still unsupported
    }
  };

  return (
    <View style={[styles.center, styles.full]} testID="update-required" accessibilityViewIsModal>
      <View style={styles.iconWrap}>
        <DownloadCloud size={26} color={colors.accent} />
      </View>
      <Text style={styles.title} accessibilityRole="header">{S.requiredTitle}</Text>
      <Text style={styles.body}>{serverMessage ?? S.requiredBody}</Text>
      <Text style={styles.muted}>{platform === 'ios' || Platform.OS === 'ios' ? S.requiredIos : S.requiredAndroid}</Text>
      {appVersion ? <Text style={styles.muted}>{S.versionLine(appVersion)}</Text> : null}
      {stillOld && !checking ? <Text style={styles.warn} accessibilityLiveRegion="polite">{S.stillRequired}</Text> : null}
      <View style={styles.actions}>
        {storeUrl ? (
          <Pressable style={styles.primary} onPress={() => void Linking.openURL(storeUrl).catch(() => undefined)} accessibilityRole="button">
            <Text style={styles.primaryText}>{S.openStore}</Text>
          </Pressable>
        ) : null}
        <Pressable style={styles.secondary} disabled={checking} onPress={() => void check()} accessibilityRole="button" accessibilityState={{ disabled: checking }}>
          <Text style={styles.secondaryText}>{checking ? S.checking : S.checkAgain}</Text>
        </Pressable>
        <Pressable style={styles.secondary} onPress={() => void signOut(api)} accessibilityRole="button">
          <Text style={styles.secondaryText}>{S.signOut}</Text>
        </Pressable>
      </View>
    </View>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    center: { flex: 1, alignItems: 'center', justifyContent: 'center', padding: spacing.xl, gap: spacing.sm },
    full: { backgroundColor: colors.bgSolid },
    iconWrap: { width: 56, height: 56, borderRadius: 28, backgroundColor: colors.accentSoft, alignItems: 'center', justifyContent: 'center', marginBottom: spacing.sm },
    title: { fontSize: 17, fontWeight: '700', color: colors.fg, textAlign: 'center' },
    body: { fontSize: 14, color: colors.textSecondary, textAlign: 'center' },
    muted: { fontSize: 12, color: colors.muted, textAlign: 'center' },
    warn: { fontSize: 13, color: colors.fg, textAlign: 'center', fontWeight: '600' },
    actions: { gap: spacing.sm, marginTop: spacing.md, alignSelf: 'stretch' },
    primary: { minHeight: 44, borderRadius: 12, backgroundColor: colors.accent, alignItems: 'center', justifyContent: 'center', paddingHorizontal: spacing.lg },
    primaryText: { color: colors.accentFg, fontWeight: '700', fontSize: 14 },
    secondary: { minHeight: 44, borderRadius: 12, backgroundColor: colors.surface2, alignItems: 'center', justifyContent: 'center', paddingHorizontal: spacing.lg, marginTop: spacing.sm },
    secondaryText: { color: colors.fg, fontWeight: '600', fontSize: 14 },
  });
}
