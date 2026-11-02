import { useState } from 'react';
import { ActivityIndicator, Alert, Linking, Pressable, StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { Check, Download, ExternalLink, FileText, Trash2, X } from 'lucide-react-native';
import ImageViewer from 'react-native-image-viewing';
import { WebView } from 'react-native-webview';
import { prettySize } from '@taskboard/app/chatEnvelope';
import { useAttachmentDownload } from '../hooks/useAttachmentDownload';
import { percentOf } from '../lib/uploadProgress';
import { cancelDownload, useDownloadState } from './downloadAttachment';
import { spacing } from '../constants/theme';
import { useThemeColors } from '../theme/ThemeProvider';
import { Modal } from '../components/Modal';
import { DownloadButton } from '../components/DownloadButton';
import { attachmentViewer, removeFromViewer, useAttachmentViewer, type AttachmentViewerState, type ViewerImage } from './attachmentViewer';

/**
 * The app's ONE attachment viewer — see attachmentViewer.ts for why every
 * tap goes through here instead of each screen building its own. Mounted
 * once in App.tsx, like CallOverlay.
 */
export function AttachmentViewerHost() {
  const state = useAttachmentViewer();
  if (!state) return null;
  if (state.kind === 'image') {
    return (
      <ImageViewer
        images={state.images.map((i) => ({ uri: i.uri }))}
        imageIndex={state.index}
        visible
        onRequestClose={attachmentViewer.close}
        onImageIndexChange={(index) => attachmentViewer.open({ ...state, index })}
        HeaderComponent={renderImageViewerHeader.bind(null, state)}
        swipeToCloseEnabled
        doubleTapToZoomEnabled
        backgroundColor="#000000"
        presentationStyle="overFullScreen"
      />
    );
  }
  if (state.kind === 'doc') return <DocPreview url={state.url} name={state.name} mime={state.mime} id={state.id} sizeBytes={state.sizeBytes} />;
  return <FileDetailsSheet name={state.name} sizeBytes={state.sizeBytes} mime={state.mime} url={state.url} id={state.id} />;
}

/**
 * The bar over the full-screen photo viewer: close on the left, the file name, and Download on the right (only for
 * a chat/channel attachment, which has an id). The download is the file itself from its signed url — the same one
 * the viewer is displaying — saved to Downloads with its original name.
 */
function ImageViewerHeader({
  image,
  position,
  total,
  onRemove,
}: {
  image: ViewerImage | undefined;
  position: number;
  total: number;
  /** Only for a picture that has not been sent yet. */
  onRemove?: () => void;
}) {
  const insets = useSafeAreaInsets();
  if (!image) return null;
  return (
    <View style={[styles.viewerHeader, { paddingTop: insets.top + spacing.sm }]}>
      <Pressable onPress={attachmentViewer.close} hitSlop={10} accessibilityRole="button" accessibilityLabel="Close">
        <X size={24} color="#fff" />
      </Pressable>
      <View style={styles.viewerTitle} accessibilityLiveRegion="polite">
        <Text style={styles.docTitleInline} numberOfLines={1}>
          {image.name}
        </Text>
        {total > 1 || image.pendingKey ? (
          <Text style={styles.viewerSub} numberOfLines={1}>
            {[image.pendingKey ? 'Not sent yet' : null, total > 1 ? `${position} of ${total}` : null].filter(Boolean).join(' · ')}
          </Text>
        ) : null}
      </View>
      {onRemove ? (
        <Pressable onPress={onRemove} hitSlop={10} accessibilityRole="button" accessibilityLabel="Remove photo from message">
          <Trash2 size={22} color="#fff" />
        </Pressable>
      ) : image.id ? (
        <DownloadButton item={{ id: image.id, name: image.name, mime: image.mime ?? 'image/jpeg', size: image.sizeBytes ?? 0 }} url={image.uri} tint="#fff" />
      ) : (
        <View style={styles.headerSpacer} />
      )}
    </View>
  );
}

/**
 * Builds the `HeaderComponent` for the image viewer above. Hoisted to module scope (rather than
 * defined inline per render) and bound to the current `state` via `Function.prototype.bind`, so
 * the viewer library never sees a freshly-created component type on every render.
 */
function renderImageViewerHeader(
  state: Extract<NonNullable<AttachmentViewerState>, { kind: 'image' }>,
  { imageIndex }: { imageIndex: number },
) {
  return (
    <ImageViewerHeader
      image={state.images[imageIndex]}
      position={imageIndex + 1}
      total={state.images.length}
      onRemove={state.pending ? () => confirmRemovePending(state, imageIndex) : undefined}
    />
  );
}

/**
 * Remove, from the preview of an UNSENT picture. It is confirmed first (a delete icon is easy to hit while swiping
 * and zooming), and what it removes is only the picture in the message being written: nothing that was sent is
 * touched. The viewer then moves on to the next picture, or closes when there is none left.
 */
function confirmRemovePending(state: Extract<NonNullable<AttachmentViewerState>, { kind: 'image' }>, index: number) {
  const image = state.images[index];
  if (!image?.pendingKey || !state.pending) return;
  const key = image.pendingKey;
  const { onRemove } = state.pending;
  Alert.alert('Remove this photo?', 'It has not been sent. It is only taken out of the message you are writing.', [
    { text: 'Keep', style: 'cancel' },
    {
      text: 'Remove',
      style: 'destructive',
      onPress: () => {
        onRemove(key);
        const remaining = removeFromViewer(state.images, key);
        if (remaining.length === 0) attachmentViewer.close();
        else attachmentViewer.open({ ...state, images: remaining, index: Math.min(index, remaining.length - 1) });
      },
    },
  ]);
}

/** PDF/plain-text preview: rendered from our OWN signed URL inside an
 *  embedded WebView surface — not the OS browser, no address bar, no Chrome
 *  tab, nothing navigated to. The URL never leaves the app. */
function DocPreview({ url, name, mime, id, sizeBytes }: { url: string; name: string; mime: string; id?: string; sizeBytes?: number }) {
  const colors = useThemeColors();
  const insets = useSafeAreaInsets();
  const [loading, setLoading] = useState(true);
  const [failed, setFailed] = useState(false);

  return (
    <View style={styles.fillBlack}>
      <View style={[styles.docHeader, { paddingTop: insets.top + spacing.sm }]}>
        <Pressable onPress={attachmentViewer.close} hitSlop={10} accessibilityRole="button" accessibilityLabel="Close">
          <X size={22} color="#fff" />
        </Pressable>
        <Text style={styles.docTitle} numberOfLines={1}>
          {name}
        </Text>
        {id ? <DownloadButton item={{ id, name, mime, size: sizeBytes ?? 0 }} url={url} tint="#fff" /> : null}
        <Pressable
          onPress={() => void Linking.openURL(url).catch(() => Alert.alert("Couldn't open this file"))}
          hitSlop={10}
          accessibilityRole="button"
          accessibilityLabel="Open externally"
        >
          <ExternalLink size={20} color="#fff" />
        </Pressable>
      </View>
      {failed ? (
        <View style={styles.center}>
          <FileText size={40} color="rgba(255,255,255,0.6)" />
          <Text style={styles.errorText}>Couldn't load this file. The link may have expired.</Text>
          <Pressable
            onPress={() => {
              setFailed(false);
              setLoading(true);
            }}
            style={[styles.retryBtn, { backgroundColor: colors.accent }]}
          >
            <Text style={[styles.retryBtnText, { color: colors.accentFg }]}>Try again</Text>
          </Pressable>
        </View>
      ) : (
        <WebView
          source={{ uri: url }}
          style={styles.fill}
          onLoadEnd={() => setLoading(false)}
          onError={() => {
            setLoading(false);
            setFailed(true);
          }}
          onHttpError={() => {
            setLoading(false);
            setFailed(true);
          }}
          // The preview only ever needs to render the one signed URL it was
          // opened with — anything the document itself tries to navigate to
          // (a link inside a PDF, say) is not part of "previewing this file"
          // and is refused rather than silently taking over the view.
          onShouldStartLoadWithRequest={(req) => req.url === url}
        />
      )}
      {loading && !failed ? (
        <View style={[styles.center, StyleSheet.absoluteFill]} pointerEvents="none">
          <ActivityIndicator color="#fff" size="large" />
        </View>
      ) : null}
    </View>
  );
}

/** The fallback for a file type nothing in-app can render: a small BlissWork
 *  sheet naming it, never a silent automatic browser open. Opening it
 *  externally is one explicit tap away. */
function FileDetailsSheet({ name, sizeBytes, mime, url, id }: { name: string; sizeBytes: number; mime: string; url: string | undefined; id?: string }) {
  const colors = useThemeColors();
  const download = useAttachmentDownload();
  const state = useDownloadState(id);
  const downloading = state?.status === 'downloading';
  return (
    <Modal visible onClose={attachmentViewer.close} title="File">
      <View style={sheetStyles.row}>
        <View style={[sheetStyles.iconWrap, { backgroundColor: colors.accentSoft }]}>
          <FileText size={26} color={colors.accent} />
        </View>
        <View style={sheetStyles.textWrap}>
          <Text style={[sheetStyles.name, { color: colors.fg }]} numberOfLines={2}>
            {name}
          </Text>
          <Text style={[sheetStyles.meta, { color: colors.muted }]}>
            {url ? `${prettySize(sizeBytes)} · ${mime}` : 'Not available'}
          </Text>
        </View>
      </View>
      {url && id ? (
        <Pressable
          onPress={() => (downloading ? cancelDownload(id) : download({ id, name, mime, size: sizeBytes }, url))}
          style={[sheetStyles.openBtn, { backgroundColor: colors.accent }]}
          accessibilityRole="button"
          accessibilityLabel={downloading ? `Cancel download of ${name}` : `Download ${name}`}
        >
          {downloading ? <ActivityIndicator size="small" color={colors.accentFg} /> : state?.status === 'done' ? <Check size={16} color={colors.accentFg} /> : <Download size={16} color={colors.accentFg} />}
          <Text style={[sheetStyles.actionText, { color: colors.accentFg }]}>
            {downloading ? (state.ratio !== null ? `Downloading ${percentOf(state.ratio)}% · tap to cancel` : 'Downloading… tap to cancel') : state?.status === 'done' ? 'Saved to Downloads' : 'Download'}
          </Text>
        </Pressable>
      ) : null}
      {url ? (
        <Pressable
          onPress={() => void Linking.openURL(url).catch(() => Alert.alert("Couldn't open this file"))}
          style={[sheetStyles.openBtn, id ? [sheetStyles.openBtnOutline, { borderColor: colors.accent }] : { backgroundColor: colors.accent }]}
          accessibilityRole="button"
        >
          <ExternalLink size={16} color={id ? colors.accent : colors.accentFg} />
          <Text style={[sheetStyles.actionText, { color: id ? colors.accent : colors.accentFg }]}>Open externally</Text>
        </Pressable>
      ) : (
        <Text style={[sheetStyles.unavailable, { color: colors.muted }]}>
          This file isn't available to you — it may have been removed, or you may not have access to the conversation it was shared in.
        </Text>
      )}
    </Modal>
  );
}

const styles = StyleSheet.create({
  fill: { flex: 1 },
  fillBlack: { flex: 1, backgroundColor: '#000' },
  center: { flex: 1, alignItems: 'center', justifyContent: 'center', gap: spacing.md, paddingHorizontal: spacing.xl },
  docHeader: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'space-between',
    paddingHorizontal: spacing.lg,
    paddingBottom: spacing.sm,
    backgroundColor: 'rgba(0,0,0,0.85)',
  },
  viewerHeader: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'space-between',
    paddingHorizontal: spacing.lg,
    paddingBottom: spacing.sm,
    backgroundColor: 'rgba(0,0,0,0.55)',
  },
  headerSpacer: { width: 32 },
  viewerTitle: { flex: 1, alignItems: 'center', marginHorizontal: spacing.md },
  docTitleInline: { color: '#fff', fontSize: 15, fontWeight: '700', textAlign: 'center' },
  viewerSub: { color: 'rgba(255,255,255,0.75)', fontSize: 12, fontWeight: '600', marginTop: 1 },
  docTitle: { flex: 1, color: '#fff', fontSize: 15, fontWeight: '700', marginHorizontal: spacing.md, textAlign: 'center' },
  errorText: { color: 'rgba(255,255,255,0.85)', fontSize: 14, textAlign: 'center' },
  retryBtn: { paddingHorizontal: spacing.lg, paddingVertical: spacing.sm, borderRadius: 20 },
  retryBtnText: { fontWeight: '700' },
});

const sheetStyles = StyleSheet.create({
  row: { flexDirection: 'row', alignItems: 'center', gap: spacing.md, paddingBottom: spacing.lg },
  iconWrap: { width: 48, height: 48, borderRadius: 24, alignItems: 'center', justifyContent: 'center' },
  textWrap: { flex: 1 },
  name: { fontSize: 16, fontWeight: '700' },
  meta: { fontSize: 13, marginTop: 2 },
  openBtn: { flexDirection: 'row', alignItems: 'center', justifyContent: 'center', gap: spacing.sm, height: 48, borderRadius: 24, marginBottom: spacing.lg },
  openBtnOutline: { borderWidth: 1 },
  actionText: { fontWeight: '700', fontSize: 15 },
  unavailable: { fontSize: 13, lineHeight: 18, marginBottom: spacing.lg },
});
