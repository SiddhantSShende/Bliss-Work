import { useMemo } from 'react';
import { ActivityIndicator, Alert, Pressable, ScrollView, StyleSheet, Text, View } from 'react-native';
import { AlertCircle, Trash2, X } from 'lucide-react-native';
import { prettySize } from '@taskboard/app/chatEnvelope';
import { radius, spacing, type ThemeColors } from '../constants/theme';
import { useThemeColors } from '../theme/ThemeProvider';
import { percentOf } from '../lib/uploadProgress';
import type { PendingAttachment, SubmitPhase } from '../hooks/useChatAttachments';
import { openPendingPreview } from '../attachments/openAttachment';
import { FileGlyph } from './FileGlyph';
import { SwipeToDelete } from './SwipeToDelete';

interface PendingAttachmentTrayProps {
  pending: PendingAttachment[];
  phase: SubmitPhase;
  /** The last send failure, if any. */
  error?: string | null;
  onRemove: (key: string) => void;
  onCancelUploads: () => void;
  /** The file taken out last, while it can still be put back. */
  justRemoved?: { name: string } | null;
  onUndo?: () => void;
}

/** The one line a row shows under its name. Exported for tests. */
export function attachmentStatusText(a: PendingAttachment, phase: SubmitPhase): string {
  const size = a.size ? `${prettySize(a.size)} · ` : '';
  switch (a.status) {
    case 'uploading':
      // A real percentage, 0..100 — never more, whatever the transport reported.
      return `Uploading ${percentOf(a.ratio)}%`;
    case 'uploaded':
      return phase === 'sending' ? `${size}Sending…` : `${size}Uploaded · waiting to send`;
    case 'failed':
      return a.error ?? 'Upload failed.';
    default:
      return `${size}Ready to send`;
  }
}

/**
 * The files picked for the next message, shown just above the composer. Picking a file only puts it here — it is
 * uploaded and sent when Send is pressed (see useChatAttachments), and each row shows which of those two things is
 * happening: "Uploading 42%" is the file going to the server, "Sending…" is the message going out.
 *
 * Looking at, and getting rid of, a picked file does not depend on one small icon:
 *  - tap a photo to PREVIEW it full screen (swipe between the picked photos; the preview has its own Remove);
 *  - swipe a row left to reveal Remove (a short pull only reveals it — a long pull removes);
 *  - press and hold a row for a menu (Preview / Remove from message);
 *  - or the ✕ at the end of the row.
 * Every one of them takes the file out of the UNSENT selection only (aborting its upload if it is under way) and
 * is followed by "Removed … Undo" for a few seconds. None can touch a message that was already sent. "Cancel
 * upload" stops the uploads in progress but keeps the files here. While the message itself is being sent none of
 * this is offered — it cannot be called back.
 */
export function PendingAttachmentTray({ pending, phase, error, onRemove, onCancelUploads, justRemoved, onUndo }: PendingAttachmentTrayProps) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  if (pending.length === 0 && !justRemoved) return null;
  const canEdit = phase !== 'sending';
  const hasPhoto = pending.some((a) => a.mime.startsWith('image/') && a.previewUri);

  const preview = (a: PendingAttachment) => void openPendingPreview(pending, a.key, onRemove);
  const menu = (a: PendingAttachment) => {
    const isPhoto = a.mime.startsWith('image/') && !!a.previewUri;
    Alert.alert(a.name, 'This has not been sent yet.', [
      ...(isPhoto ? [{ text: 'Preview', onPress: () => preview(a) }] : []),
      { text: 'Remove from message', style: 'destructive' as const, onPress: () => onRemove(a.key) },
      { text: 'Cancel', style: 'cancel' as const },
    ]);
  };

  return (
    <View style={styles.wrap} accessibilityLiveRegion="polite">
      {phase === 'uploading' ? (
        <View style={styles.header}>
          <ActivityIndicator size="small" color={colors.accent} />
          <Text style={styles.headerText}>Uploading {pending.length === 1 ? 'file' : `${pending.length} files`}…</Text>
          <Pressable onPress={onCancelUploads} hitSlop={8} accessibilityRole="button" accessibilityLabel="Cancel upload">
            <Text style={styles.cancel}>Cancel upload</Text>
          </Pressable>
        </View>
      ) : null}
      {pending.length > 0 ? (
        <ScrollView style={styles.scroll} keyboardShouldPersistTaps="handled">
          {pending.map((a) => {
            const isPhoto = a.mime.startsWith('image/') && !!a.previewUri;
            const row = (
              <Pressable
                onLongPress={canEdit ? () => menu(a) : undefined}
                delayLongPress={350}
                style={styles.row}
                accessibilityHint={canEdit ? 'Press and hold for more options' : undefined}
              >
                {isPhoto ? (
                  <Pressable onPress={() => preview(a)} hitSlop={4} accessibilityRole="button" accessibilityLabel={`Preview ${a.name}`}>
                    <FileGlyph mime={a.mime} name={a.name} uri={a.previewUri} size={THUMB} />
                  </Pressable>
                ) : (
                  <FileGlyph mime={a.mime} name={a.name} uri={a.previewUri} size={THUMB} />
                )}
                <View style={styles.textWrap}>
                  <Text style={styles.name} numberOfLines={1}>
                    {a.name}
                  </Text>
                  <View style={styles.statusLine}>
                    {a.status === 'failed' ? <AlertCircle size={12} color={colors.danger} /> : null}
                    <Text style={[styles.meta, a.status === 'failed' && styles.error]} numberOfLines={a.status === 'failed' ? 3 : 1}>
                      {attachmentStatusText(a, phase)}
                    </Text>
                  </View>
                  {a.status === 'uploading' ? (
                    <View style={styles.track} accessibilityRole="progressbar" accessibilityValue={{ min: 0, max: 100, now: percentOf(a.ratio) }}>
                      <View style={[styles.fill, { width: `${percentOf(a.ratio)}%` }]} />
                    </View>
                  ) : null}
                </View>
                {canEdit ? (
                  <Pressable onPress={() => onRemove(a.key)} hitSlop={8} style={styles.remove} accessibilityRole="button" accessibilityLabel={`Remove ${a.name}`}>
                    <X size={18} color={colors.fg} />
                  </Pressable>
                ) : null}
              </Pressable>
            );
            return canEdit ? (
              <SwipeToDelete
                key={a.key}
                swipeId={a.key}
                onDelete={() => onRemove(a.key)}
                actionLabel={`Confirm removing ${a.name}`}
                deleteActionComponent={
                  <View style={styles.swipeAction}>
                    <Trash2 size={20} color="#ffffff" />
                    <Text style={styles.swipeActionText}>Remove</Text>
                  </View>
                }
              >
                <View style={styles.swipeRow}>{row}</View>
              </SwipeToDelete>
            ) : (
              <View key={a.key}>{row}</View>
            );
          })}
        </ScrollView>
      ) : null}
      {justRemoved && onUndo ? (
        <View style={styles.undoBar} accessibilityRole="alert">
          <Text style={styles.undoText} numberOfLines={1}>
            Removed {justRemoved.name}
          </Text>
          <Pressable onPress={onUndo} hitSlop={10} accessibilityRole="button" accessibilityLabel={`Undo removing ${justRemoved.name}`}>
            <Text style={styles.undoAction}>Undo</Text>
          </Pressable>
        </View>
      ) : null}
      {error ? (
        <View style={styles.errorBanner}>
          <AlertCircle size={14} color={colors.danger} />
          <Text style={styles.errorBannerText}>
            {error} Tap Send to try again.
          </Text>
        </View>
      ) : pending.some((a) => a.status === 'failed') ? (
        <Text style={styles.hint}>Tap Send to retry the failed files, or swipe a row to remove it.</Text>
      ) : hasPhoto && canEdit && phase === 'idle' ? (
        <Text style={styles.hint}>Nothing is sent until you tap Send. Tap a photo to preview it; swipe a row left to remove it.</Text>
      ) : null}
    </View>
  );
}

/** Thumbnail size: big enough to recognise a photo and to tap. */
const THUMB = 56;

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    wrap: {
      backgroundColor: colors.surface,
      borderTopWidth: StyleSheet.hairlineWidth,
      borderTopColor: colors.border,
      paddingHorizontal: spacing.md,
      paddingVertical: spacing.xs,
    },
    header: { flexDirection: 'row', alignItems: 'center', gap: spacing.sm, paddingVertical: 4 },
    headerText: { flex: 1, fontSize: 12, fontWeight: '600', color: colors.muted },
    cancel: { fontSize: 13, fontWeight: '700', color: colors.accent },
    scroll: { maxHeight: 236 },
    row: { flexDirection: 'row', alignItems: 'center', gap: spacing.sm, paddingVertical: 8 },
    textWrap: { flex: 1, gap: 2 },
    name: { fontSize: 13, fontWeight: '600', color: colors.fg },
    statusLine: { flexDirection: 'row', alignItems: 'center', gap: 4 },
    meta: { flexShrink: 1, fontSize: 11, color: colors.muted },
    error: { color: colors.danger },
    track: { height: 4, borderRadius: 2, backgroundColor: colors.surface2, overflow: 'hidden', marginTop: 2 },
    fill: { height: 4, borderRadius: 2, backgroundColor: colors.accent },
    remove: { width: 36, height: 36, borderRadius: radius.pill, alignItems: 'center', justifyContent: 'center', backgroundColor: colors.surface2 },
    // Opaque, so the red Remove strip is only ever seen while the row is pulled aside.
    swipeRow: { backgroundColor: colors.surface },
    swipeAction: { alignItems: 'center', justifyContent: 'center', gap: 2 },
    swipeActionText: { color: '#ffffff', fontSize: 11, fontWeight: '700' },
    undoBar: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', gap: spacing.md, paddingVertical: 8 },
    undoText: { flex: 1, fontSize: 13, color: colors.fg },
    undoAction: { fontSize: 14, fontWeight: '800', color: colors.accent },
    errorBanner: { flexDirection: 'row', alignItems: 'flex-start', gap: spacing.xs, paddingVertical: 4 },
    errorBannerText: { flex: 1, fontSize: 12, color: colors.danger },
    hint: { fontSize: 11, color: colors.muted, paddingVertical: 4 },
  });
}
