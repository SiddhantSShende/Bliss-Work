import { createContext, useContext, useMemo, type ReactNode } from 'react';
import { ArrowLeft, Check } from 'lucide-react-native';
import { KeyboardAvoidingView, Pressable, StyleSheet, Text, View } from 'react-native';
import { errorText } from '@taskboard/app/lib/errorText';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { Button } from '../components/Button';
import { Modal } from '../components/Modal';
import { spacing, type ThemeColors } from '../constants/theme';
import { useThemeColors } from '../theme/ThemeProvider';
import { friendlyError } from '../components/QueryState';
import { NO_INTERNET_MESSAGE, isNetworkFailure } from './networkError';

/**
 * How a quick flow is presented. 'screen' (default): the full-screen frame the in-app / iOS flow
 * uses. 'sheet': the launcher quick-action dialog (QuickActionActivity), a bottom sheet over the
 * launcher — see QuickRoot.tsx.
 */
export const QuickPresentation = createContext<'screen' | 'sheet'>('screen');

/** Network-level failures read as "no internet", never as a generic/blank error. */
export function quickError(e: unknown): string {
  return isNetworkFailure(errorText(e)) ? NO_INTERNET_MESSAGE : friendlyError(e);
}

/** Frame of every quick-action flow: back/close, title, content. No tab bar. */
export function QuickFrame({ title, onBack, children }: { title: string; onBack: () => void; children: ReactNode }) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const insets = useSafeAreaInsets();
  const sheet = useContext(QuickPresentation) === 'sheet';
  if (sheet) {
    // The card (QuickRoot) already carries the BlissWork header, the tabs and the close button.
    return <View style={styles.sheetFrame}>{children}</View>;
  }
  return (
    <KeyboardAvoidingView style={[styles.frame, { paddingTop: insets.top }]} behavior="padding">
      <View style={styles.header}>
        <Pressable onPress={onBack} hitSlop={10} accessibilityRole="button" accessibilityLabel="Back">
          <ArrowLeft size={22} color={colors.fg} />
        </Pressable>
        <Text style={styles.title}>{title}</Text>
      </View>
      {children}
    </KeyboardAvoidingView>
  );
}

/** Single-select marker (radio). */
const radioDotStyles = StyleSheet.create({
  radioDot: { width: 24, height: 24, borderRadius: 12, borderWidth: 2, alignItems: 'center', justifyContent: 'center' },
});

export function RadioDot({ selected }: { selected: boolean }) {
  const colors = useThemeColors();
  return (
    <View
      style={[
        radioDotStyles.radioDot,
        {
          borderColor: selected ? colors.accent : colors.border,
          backgroundColor: selected ? colors.accent : 'transparent',
        },
      ]}
    >
      {selected ? <Check size={14} color={colors.accentFg} /> : null}
    </View>
  );
}

/**
 * The success state, on the glass sheet: shown only after the backend confirmed
 * the action. "Done" returns to the launcher (or the app), "Another" resets the form.
 */
export function QuickDone({ visible, message, anotherLabel, onDone, onAnother }: { visible: boolean; message: string; anotherLabel: string; onDone: () => void; onAnother: () => void }) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const sheet = useContext(QuickPresentation) === 'sheet';
  const body = (
    <View style={styles.doneWrap}>
      <View style={styles.doneIcon}>
        <Check size={28} color={colors.accentFg} />
      </View>
      <Text style={styles.doneText}>{message}</Text>
      <View style={styles.doneActions}>
        <Button title={anotherLabel} variant="ghost" onPress={onAnother} style={styles.half} />
        <Button title="Done" onPress={onDone} style={styles.half} />
      </View>
    </View>
  );
  // In the launcher sheet there is no GlassProvider (and no app behind to blur): the result simply
  // covers the sheet's content.
  if (sheet) return visible ? <View style={styles.doneCover}>{body}</View> : null;
  return (
    <Modal visible={visible} onClose={onDone} variant="center" title="Done">
      {body}
    </Modal>
  );
}

export function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    frame: { flex: 1, backgroundColor: colors.bg },
    sheetFrame: { flex: 1 },
        doneCover: { ...StyleSheet.absoluteFill, backgroundColor: colors.bgSolid, alignItems: 'center', justifyContent: 'center', padding: spacing.lg },
    header: { flexDirection: 'row', alignItems: 'center', gap: spacing.md, paddingHorizontal: spacing.lg, paddingVertical: spacing.md },
    title: { fontSize: 18, fontWeight: '700', color: colors.fg },
    doneWrap: { alignItems: 'center', gap: spacing.md, paddingBottom: spacing.sm },
    doneIcon: { width: 56, height: 56, borderRadius: 28, backgroundColor: colors.success, alignItems: 'center', justifyContent: 'center' },
    doneText: { fontSize: 15, fontWeight: '600', color: colors.fg, textAlign: 'center' },
    doneActions: { flexDirection: 'row', gap: spacing.sm, alignSelf: 'stretch' },
    half: { flex: 1 },
  });
}
