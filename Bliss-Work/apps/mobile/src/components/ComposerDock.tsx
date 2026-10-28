import type { ReactNode } from 'react';
import { StyleSheet, View } from 'react-native';

/**
 * The reply banner, attachment tray and composer at the bottom of a chat or channel.
 *
 * While messages are being selected they are not shown — but they must keep their SPACE. The message list is
 * inverted, so it is anchored to its bottom edge: if this block were unmounted the list would grow downward by the
 * composer's height and every message, whatever the scroll position, would slide down by that much the moment
 * selection began (and back up when it ended). Keeping the block mounted but invisible and untouchable leaves the
 * viewport — and therefore the scroll position — exactly where it was. Being mounted also keeps the typed draft,
 * the picked attachments and the composer's own state untouched across a selection.
 */
export function ComposerDock({
  hidden,
  children,
}: {
  hidden: boolean;
  children: ReactNode;
}) {
  return (
    <View
      style={hidden ? styles.hidden : undefined}
      pointerEvents={hidden ? 'none' : 'auto'}
      accessibilityElementsHidden={hidden}
      importantForAccessibility={hidden ? 'no-hide-descendants' : 'auto'}
    >
      {children}
    </View>
  );
}

const styles = StyleSheet.create({
  hidden: { opacity: 0 },
});
