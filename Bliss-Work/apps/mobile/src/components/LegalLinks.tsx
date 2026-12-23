import { useMemo } from 'react';
import { Linking, Pressable, StyleSheet, Text, View } from 'react-native';
import { LEGAL_URLS } from '@taskboard/shared';
import { spacing, type ThemeColors } from '../constants/theme';
import { useThemeColors } from '../theme/ThemeProvider';

/**
 * Privacy Policy + Terms of Service for the signed-out screens (MSA-14).
 * Opens the public pages in the system browser; works without a session.
 * The URLs are the shared ones (packages/shared/src/legal.ts), the same the
 * web/desktop app link to.
 */
export function LegalLinks() {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  return (
    <View style={styles.row}>
      <Pressable
        accessibilityRole="link"
        accessibilityLabel="Privacy Policy"
        accessibilityHint="Opens in your browser"
        onPress={() => void Linking.openURL(LEGAL_URLS.privacyPolicy)}
        hitSlop={8}
      >
        <Text style={styles.link}>Privacy Policy</Text>
      </Pressable>
      <Pressable
        accessibilityRole="link"
        accessibilityLabel="Terms of Service"
        accessibilityHint="Opens in your browser"
        onPress={() => void Linking.openURL(LEGAL_URLS.termsOfService)}
        hitSlop={8}
      >
        <Text style={styles.link}>Terms of Service</Text>
      </Pressable>
    </View>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    row: { flexDirection: 'row', justifyContent: 'center', gap: spacing.xl, paddingVertical: spacing.sm },
    link: { fontSize: 12, fontWeight: '600', color: colors.accent, textDecorationLine: 'underline' },
  });
}
