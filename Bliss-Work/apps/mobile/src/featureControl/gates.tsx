import { useMemo, type ComponentType, type ReactNode } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import type { FeatureId } from '@taskboard/app/lib/featureControl/catalogue';
import { spacing, type ThemeColors } from '../constants/theme';
import { useThemeColors } from '../theme/ThemeProvider';
import { useMobileFeature } from './context';
import { OTA_STRINGS as S } from './strings';

/**
 * PRESENTATION ONLY. A switched-off module is hidden/blocked in the UI; the backend still enforces authentication,
 * RBAC and tenant isolation on every request regardless of what these components render. An old binary, a modified
 * client or a direct API call is unaffected by a remote kill switch (see docs/mobile-ota/SECURITY.md).
 */

const gatedCache = new WeakMap<ComponentType<any>, Map<FeatureId, ComponentType<any>>>();

/**
 * Wrap a screen so that, when `feature` is switched off, it renders the calm "temporarily unavailable" state instead —
 * no crash, no blank page, no redirect loop. Direct navigation (a deep link, a notification, a stale back stack) lands
 * here too, because the guard is on the SCREEN, not on the buttons that lead to it.
 *
 * The wrapper is memoised per (component, feature) so React Navigation never sees a new component type on re-render.
 */
export function gated<P extends object>(Screen: ComponentType<P>, feature: FeatureId): ComponentType<P> {
  let perFeature = gatedCache.get(Screen);
  if (!perFeature) gatedCache.set(Screen, (perFeature = new Map()));
  const hit = perFeature.get(feature);
  if (hit) return hit as ComponentType<P>;
  const Gated = (props: P) => (useMobileFeature(feature) ? <Screen {...props} /> : <FeatureUnavailable navigation={(props as any).navigation} />);
  Gated.displayName = `Gated(${feature}:${Screen.displayName || Screen.name || 'Screen'})`;
  perFeature.set(feature, Gated);
  return Gated;
}

export function FeatureGate({ feature, children, fallback = null }: { feature: FeatureId; children: ReactNode; fallback?: ReactNode }) {
  return useMobileFeature(feature) ? <>{children}</> : <>{fallback}</>;
}

export function FeatureUnavailable({ navigation }: { navigation?: { navigate?: (...a: any[]) => void; getParent?: () => any } }) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const goHome = () => {
    const nav = navigation?.getParent?.() ?? navigation;
    nav?.navigate?.('Home');
  };
  return (
    <View style={styles.center} testID="feature-unavailable" accessibilityRole="alert">
      <View style={styles.iconWrap}>
        {/* No icon library here on purpose: navigators import this file, and it must stay free of native/ESM dependencies. */}
        <Text style={styles.glyph} accessibilityElementsHidden importantForAccessibility="no">!</Text>
      </View>
      <Text style={styles.title} accessibilityRole="header">{S.unavailableTitle}</Text>
      <Text style={styles.body}>{S.unavailableHint}</Text>
      {navigation ? (
        <Pressable style={styles.secondary} onPress={goHome} accessibilityRole="button" accessibilityLabel={S.unavailableBack}>
          <Text style={styles.secondaryText}>{S.unavailableBack}</Text>
        </Pressable>
      ) : null}
    </View>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    center: { flex: 1, alignItems: 'center', justifyContent: 'center', padding: spacing.xl, gap: spacing.sm },
    full: { backgroundColor: colors.bgSolid },
    iconWrap: { width: 56, height: 56, borderRadius: 28, backgroundColor: colors.accentSoft, alignItems: 'center', justifyContent: 'center', marginBottom: spacing.sm },
    glyph: { fontSize: 24, fontWeight: '800', color: colors.accent },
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
