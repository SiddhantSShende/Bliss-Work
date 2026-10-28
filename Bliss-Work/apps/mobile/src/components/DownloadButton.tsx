import { useMemo } from 'react';
import { ActivityIndicator, Pressable, StyleSheet, Text, View, type StyleProp, type ViewStyle } from 'react-native';
import { Check, Download } from 'lucide-react-native';
import { cancelDownload, useDownloadState } from '../attachments/downloadAttachment';
import { useAttachmentDownload, type DownloadableAttachment } from '../hooks/useAttachmentDownload';
import { percentOf } from '../lib/uploadProgress';
import { radius, type ThemeColors } from '../constants/theme';
import { useThemeColors } from '../theme/ThemeProvider';

interface DownloadButtonProps {
  item: DownloadableAttachment;
  /** The attachment's signed url right now (undefined while loading / not available — the button is then not drawn). */
  url: string | undefined;
  /** Icon colour on a bubble: white on the sender's own gradient bubble. */
  tint?: string;
  /** Draw a dark round chip behind the icon, for sitting on top of a photo. */
  overlay?: boolean;
  /** Long-pressing the button must still open the message's reactions. */
  onLongPress?: () => void;
  style?: StyleProp<ViewStyle>;
}

/**
 * The download control on an image or file: a download icon that becomes a spinner with a percentage while the
 * file is coming down (tap it to cancel), then a ✓. It shares its state per attachment id with every other
 * place that offers the same file, so two copies on screen never start two downloads.
 */
export function DownloadButton({ item, url, tint, overlay, onLongPress, style }: DownloadButtonProps) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const state = useDownloadState(item.id);
  const download = useAttachmentDownload();
  if (!url) return null;
  const ink = overlay ? '#ffffff' : (tint ?? colors.accent);

  const downloading = state?.status === 'downloading';
  const label = downloading ? `Cancel download of ${item.name}` : state?.status === 'done' ? `${item.name} saved` : `Download ${item.name}`;

  return (
    <Pressable
      onPress={() => (downloading ? cancelDownload(item.id) : download(item, url))}
      onLongPress={onLongPress}
      delayLongPress={300}
      hitSlop={8}
      style={[styles.button, overlay && styles.overlay, style]}
      accessibilityRole="button"
      accessibilityLabel={label}
    >
      {downloading ? (
        <View style={styles.progress}>
          <ActivityIndicator size="small" color={ink} />
          {state.ratio !== null ? <Text style={[styles.percent, { color: ink }]}>{percentOf(state.ratio)}%</Text> : null}
        </View>
      ) : state?.status === 'done' ? (
        <Check size={16} color={ink} />
      ) : (
        <Download size={16} color={ink} />
      )}
    </Pressable>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    button: { minWidth: 32, height: 32, alignItems: 'center', justifyContent: 'center', borderRadius: radius.pill },
    overlay: { backgroundColor: 'rgba(0,0,0,0.55)', paddingHorizontal: 6 },
    progress: { flexDirection: 'row', alignItems: 'center', gap: 4 },
    percent: { fontSize: 11, fontWeight: '700' },
  });
}
