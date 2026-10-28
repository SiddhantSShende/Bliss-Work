import { useMemo, useState } from 'react';
import { FileText, Image as ImageIcon, Link2, Play } from 'lucide-react-native';
import { ActivityIndicator, Alert, Image, Linking, Pressable, StyleSheet, Text, useWindowDimensions, View } from 'react-native';
import { prettySize } from '@taskboard/app/chatEnvelope';
import { useAttachmentLinks } from '@taskboard/app/lib/useAttachmentLinks';
import { openAttachment, openImageGroup } from '../../../attachments/openAttachment';
import { useCalls } from '../../../calls/CallProvider';
import { Button } from '../../../components/Button';
import { EmptyState } from '../../../components/EmptyState';
import { ErrorState } from '../../../components/QueryState';
import { Tabs } from '../../../components/Tab';
import { useChannelMessages } from '../../../hooks/useChannels';
import { collectChannelShared, type SharedFile } from '../../../lib/channelShared';
import { spacing, type ThemeColors } from '../../../constants/theme';
import { useThemeColors } from '../../../theme/ThemeProvider';
import { Section } from './Section';

type TabKey = 'media' | 'links' | 'docs';

/** Rows revealed per "Show more" press, so a channel with thousands of items never mounts them all. */
const PAGE = 24;
const GRID_COLUMNS = 3;
const GRID_GAP = spacing.xs;

const dateOf = (iso: string) => new Date(iso).toLocaleDateString();

/**
 * Media / Links / Docs for this channel, from the same message history the conversation screen
 * already holds (one shared query), so nothing is fetched twice. Items are de-duplicated and
 * tombstoned messages contribute nothing. "Load older messages" pages further back — as far as the API
 * pages; older history is not in this view until it is loaded.
 *
 * Opening goes through the app's existing handlers: images open the in-app lightbox, other files the
 * existing viewer / details sheet (a signed, server-checked URL resolved per attachment), and links
 * through the call-link-aware opener — http(s) only (see lib/channelShared.safeHttpUrl).
 */
export function SharedContentSection({ channelId }: { channelId: string }) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const { width } = useWindowDimensions();
  const { openCallLink } = useCalls();
  const { messages, isLoading, isError, error, refetch, hasNextPage, fetchNextPage, isFetchingNextPage } = useChannelMessages(channelId);
  const [tab, setTab] = useState<TabKey>('media');
  const [limits, setLimits] = useState<Record<TabKey, number>>({ media: PAGE, links: PAGE, docs: PAGE });

  const shared = useMemo(() => collectChannelShared(messages), [messages]);
  const visibleMedia = shared.media.slice(0, limits.media);
  const visibleDocs = shared.docs.slice(0, limits.docs);
  const visibleLinks = shared.links.slice(0, limits.links);

  // Signed URLs for just what is on screen: posters (or the image itself) for the grid, files for docs.
  const wanted = useMemo(
    () => (tab === 'media' ? visibleMedia.map((f) => f.item.thumbId ?? f.item.id) : tab === 'docs' ? visibleDocs.map((f) => f.item.id) : []),
    [tab, visibleMedia, visibleDocs],
  );
  const { urlFor } = useAttachmentLinks(wanted);

  const cell = Math.floor((width - spacing.lg * 2 - spacing.md * 2 - GRID_GAP * (GRID_COLUMNS - 1)) / GRID_COLUMNS);

  const openLink = (url: string) => {
    // A BlissWork call link joins in-app; every other http(s) link opens as it does everywhere else in the app.
    if (openCallLink(url)) return;
    Linking.openURL(url).catch(() => Alert.alert("Couldn't open link", 'No app could open this link.'));
  };
  const showMore = () => setLimits((l) => ({ ...l, [tab]: l[tab] + PAGE }));
  const total = tab === 'media' ? shared.media.length : tab === 'docs' ? shared.docs.length : shared.links.length;
  const shown = tab === 'media' ? visibleMedia.length : tab === 'docs' ? visibleDocs.length : visibleLinks.length;

  const fileRow = (f: SharedFile) => (
    <Pressable
      key={f.item.id}
      onPress={() => openAttachment(f.item, urlFor(f.item.id))}
      style={styles.row}
      accessibilityRole="button"
      accessibilityLabel={`${f.item.name}, ${prettySize(f.item.size)}, shared ${dateOf(f.sentAt)}`}
    >
      <View style={styles.rowIcon}>
        <FileText size={18} color={colors.accent} />
      </View>
      <View style={styles.rowText}>
        <Text style={styles.rowTitle} numberOfLines={1}>
          {f.item.name}
        </Text>
        <Text style={styles.rowMeta} numberOfLines={1}>
          {[prettySize(f.item.size), dateOf(f.sentAt), f.sender].filter(Boolean).join(' · ')}
        </Text>
      </View>
    </Pressable>
  );

  return (
    <Section title="Media, links and docs">
      <Tabs
        tabs={[
          { key: 'media', label: `Media${isLoading ? '' : ` (${shared.media.length})`}` },
          { key: 'links', label: `Links${isLoading ? '' : ` (${shared.links.length})`}` },
          { key: 'docs', label: `Docs${isLoading ? '' : ` (${shared.docs.length})`}` },
        ]}
        active={tab}
        onChange={setTab}
      />
      <View style={styles.body}>
        {isLoading ? (
          <ActivityIndicator color={colors.accent} accessibilityLabel="Loading shared content" style={styles.pad} />
        ) : isError && messages.length === 0 ? (
          <ErrorState title="Unable to load shared content" error={error} onRetry={() => void refetch()} />
        ) : tab === 'media' ? (
          shared.media.length === 0 ? (
            <EmptyState icon={ImageIcon} title="No media yet" subtitle="Photos and videos shared in this channel show up here." />
          ) : (
            <View style={styles.grid}>
              {visibleMedia.map((f) => {
                const uri = urlFor(f.item.thumbId ?? f.item.id);
                const isVideo = f.item.mime.startsWith('video/');
                // A video has no frame of its own to show: only its poster, when it has one.
                const posterUri = isVideo ? (f.item.thumbId ? uri : undefined) : uri;
                return (
                  <Pressable
                    key={f.item.id}
                    onPress={() =>
                      isVideo
                        ? openAttachment(f.item, urlFor(f.item.id))
                        : openImageGroup(
                            shared.media.map((m) => m.item),
                            (i) => urlFor(i.id),
                            f.item,
                          )
                    }
                    style={[styles.cell, { width: cell, height: cell }]}
                    accessibilityRole="imagebutton"
                    accessibilityLabel={`${isVideo ? 'Video' : 'Photo'} ${f.item.name}, shared ${dateOf(f.sentAt)}`}
                  >
                    {posterUri ? (
                      <Image source={{ uri: posterUri }} style={styles.thumb} resizeMode="cover" />
                    ) : (
                      <View style={[styles.thumb, styles.thumbEmpty]}>
                        {!isVideo && uri === undefined ? <ActivityIndicator size="small" color={colors.muted} /> : <ImageIcon size={20} color={colors.muted} />}
                      </View>
                    )}
                    {isVideo ? (
                      <View style={styles.play}>
                        <Play size={14} color="#fff" fill="#fff" />
                      </View>
                    ) : null}
                  </Pressable>
                );
              })}
            </View>
          )
        ) : tab === 'links' ? (
          shared.links.length === 0 ? (
            <EmptyState icon={Link2} title="No links yet" subtitle="Links shared in this channel show up here." />
          ) : (
            visibleLinks.map((l) => (
              <Pressable
                key={l.url}
                onPress={() => openLink(l.url)}
                style={styles.row}
                accessibilityRole="link"
                accessibilityLabel={`Link to ${l.host}, shared ${dateOf(l.sentAt)}`}
              >
                <View style={styles.rowIcon}>
                  <Link2 size={18} color={colors.accent} />
                </View>
                <View style={styles.rowText}>
                  <Text style={styles.rowTitle} numberOfLines={1}>
                    {l.host}
                  </Text>
                  <Text style={styles.rowUrl} numberOfLines={1}>
                    {l.url}
                  </Text>
                  <Text style={styles.rowMeta} numberOfLines={1}>
                    {[dateOf(l.sentAt), l.sender].filter(Boolean).join(' · ')}
                  </Text>
                </View>
              </Pressable>
            ))
          )
        ) : shared.docs.length === 0 ? (
          <EmptyState icon={FileText} title="No documents yet" subtitle="Files shared in this channel show up here." />
        ) : (
          visibleDocs.map(fileRow)
        )}

        {!isLoading && total > shown ? (
          <Button title={`Show more (${total - shown})`} variant="ghost" onPress={showMore} style={styles.more} />
        ) : null}
        {!isLoading && hasNextPage ? (
          <Button
            title={isFetchingNextPage ? 'Loading…' : 'Load older messages'}
            variant="ghost"
            loading={isFetchingNextPage}
            onPress={() => void fetchNextPage()}
            style={styles.more}
          />
        ) : null}
      </View>
    </Section>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    body: { paddingTop: spacing.md },
    pad: { paddingVertical: spacing.lg },
    grid: { flexDirection: 'row', flexWrap: 'wrap', gap: GRID_GAP },
    cell: { borderRadius: 10, overflow: 'hidden', backgroundColor: colors.surface2 },
    thumb: { width: '100%', height: '100%' },
    thumbEmpty: { alignItems: 'center', justifyContent: 'center' },
    play: { position: 'absolute', right: 6, bottom: 6, width: 22, height: 22, borderRadius: 11, backgroundColor: 'rgba(0,0,0,0.55)', alignItems: 'center', justifyContent: 'center' },
    row: { flexDirection: 'row', alignItems: 'center', gap: spacing.md, paddingVertical: spacing.sm },
    rowIcon: { width: 40, height: 40, borderRadius: 10, backgroundColor: colors.accentSoft, alignItems: 'center', justifyContent: 'center' },
    rowText: { flex: 1, gap: 1 },
    rowTitle: { fontSize: 14, fontWeight: '600', color: colors.fg },
    rowUrl: { fontSize: 12, color: colors.accent },
    rowMeta: { fontSize: 12, color: colors.muted },
    more: { marginTop: spacing.sm },
  });
}
