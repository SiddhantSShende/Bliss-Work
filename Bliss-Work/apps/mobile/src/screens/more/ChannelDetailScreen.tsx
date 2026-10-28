import { useMemo } from 'react';
import { ArrowLeft, Hash, Lock, Pencil, Users } from 'lucide-react-native';
import { ActivityIndicator, Pressable, ScrollView, StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import type { NativeStackScreenProps } from '@react-navigation/native-stack';
import { useQuery } from '@tanstack/react-query';
import { useRuntime } from '@taskboard/app/lib/runtime';
import { useUserLabels } from '@taskboard/app/lib/userLabel';
import { Button } from '../../components/Button';
import { qk } from '../../hooks/queryKeys';
import { useJoinChannel } from '../../hooks/useChannels';
import { spacing, type ThemeColors } from '../../constants/theme';
import { useThemeColors } from '../../theme/ThemeProvider';
import type { MoreStackParamList } from '../../navigation/types';
import { MembersSection } from './channelInfo/MembersSection';
import { NotificationsSection } from './channelInfo/NotificationsSection';
import { Section } from './channelInfo/Section';
import { SharedContentSection } from './channelInfo/SharedContentSection';
import { StarredSection } from './channelInfo/StarredSection';

type Props = NativeStackScreenProps<MoreStackParamList, 'ChannelDetail'>;

/**
 * Channel Info — opened by tapping the channel's name (or the info button) in the conversation.
 * One scrolling screen, five sections in this order:
 *
 *   1. Name and details   2. Members   3. Media, links and docs   4. Notifications   5. Starred messages
 *
 * Back returns to the SAME conversation: it is a stack screen pushed on top of it, so the conversation
 * (and its scroll position) is still mounted underneath.
 *
 * What is NOT here, because the data model has none: a channel description and a channel image. ChannelDTO
 * carries name, member count, public/private, creator and the caller's role — those are shown. Editing
 * (rename) is the existing Channel Settings screen, offered only to an owner/admin; the server re-checks.
 */
export function ChannelDetailScreen({ route, navigation }: Props) {
  const { channelId, channelName } = route.params;
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const insets = useSafeAreaInsets();
  const { api } = useRuntime();
  const join = useJoinChannel();

  const { data: channel, isLoading } = useQuery({
    queryKey: qk.channels,
    queryFn: () => api.channels(),
    select: (all) => all.find((c) => c.id === channelId),
  });

  const name = channel?.name ?? channelName;
  // `myRole` is "" when the caller is not a member (ChannelDTO). Assume membership only until the list has answered.
  const isMember = channel ? channel.myRole.length > 0 : true;
  const canEdit = channel?.myRole === 'owner' || channel?.myRole === 'admin';
  const { nameOf } = useUserLabels(useMemo(() => (channel?.createdBy ? [channel.createdBy] : []), [channel?.createdBy]));

  return (
    <View style={[styles.flex, { paddingTop: insets.top }]}>
      <View style={styles.header}>
        <Pressable onPress={() => navigation.goBack()} hitSlop={8} accessibilityRole="button" accessibilityLabel="Back to channel">
          <ArrowLeft size={22} color={colors.fg} />
        </Pressable>
        <Text style={styles.headerTitle} accessibilityRole="header">
          Channel info
        </Text>
        <View style={styles.headerSpacer} />
      </View>

      <ScrollView contentContainerStyle={[styles.content, { paddingBottom: insets.bottom + spacing['2xl'] }]} showsVerticalScrollIndicator={false}>
        {/* 1 — name and details */}
        <View style={styles.banner}>
          <View style={styles.bannerIcon}>{channel?.isLocked ? <Lock size={32} color={colors.accent} /> : <Hash size={32} color={colors.accent} />}</View>
          <Text style={styles.bannerName} accessibilityRole="header">
            {name}
          </Text>
          {isLoading ? (
            <ActivityIndicator color={colors.accent} style={{ marginTop: spacing.sm }} />
          ) : (
            <View style={styles.metaRow}>
              <View style={styles.metaItem}>
                <Users size={14} color={colors.muted} />
                <Text style={styles.metaText}>{channel ? `${channel.memberCount} ${channel.memberCount === 1 ? 'member' : 'members'}` : '—'}</Text>
              </View>
              <View style={styles.metaItem}>
                {channel?.isLocked ? <Lock size={14} color={colors.muted} /> : <Hash size={14} color={colors.muted} />}
                <Text style={styles.metaText}>{channel?.isLocked ? 'Private channel' : 'Public channel'}</Text>
              </View>
            </View>
          )}
          {channel?.createdBy ? <Text style={styles.created}>Created by {nameOf(channel.createdBy)}</Text> : null}
          {canEdit ? (
            <Pressable
              onPress={() => navigation.navigate('ChannelSettings', { channelId, channelName: name })}
              style={styles.editBtn}
              accessibilityRole="button"
              accessibilityLabel="Edit channel"
            >
              <Pencil size={14} color={colors.accent} />
              <Text style={styles.editText}>Edit</Text>
            </Pressable>
          ) : null}
          {!isLoading && !isMember ? <Button title="Join" loading={join.isPending} onPress={() => join.mutate(channelId)} style={styles.joinBtn} /> : null}
        </View>

        {/* 2 — members */}
        {isMember ? (
          <MembersSection channelId={channelId} onSeeAll={() => navigation.navigate('ChannelMembers', { channelId, channelName: name })} />
        ) : (
          <Section title="Members">
            <Text style={styles.joinHint}>Join this channel to see who is in it.</Text>
          </Section>
        )}

        {/* 3 — media, links and docs · 4 — notifications · 5 — starred messages (members only: the server refuses everyone else) */}
        {isMember ? (
          <>
            <SharedContentSection channelId={channelId} />
            <NotificationsSection channelId={channelId} />
            <StarredSection
              channelId={channelId}
              onOpen={(message) => navigation.popTo('ChannelConversation', { channelId, channelName: name, focusMessageId: message.id })}
            />
          </>
        ) : null}
      </ScrollView>
    </View>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    flex: { flex: 1, backgroundColor: colors.bg },
    header: {
      flexDirection: 'row',
      alignItems: 'center',
      justifyContent: 'space-between',
      paddingHorizontal: spacing.lg,
      paddingVertical: spacing.md,
    },
    headerTitle: { flex: 1, fontSize: 16, fontWeight: '700', color: colors.fg, textAlign: 'center' },
    headerSpacer: { width: 22 },
    content: { paddingTop: spacing.sm },
    banner: { alignItems: 'center', paddingVertical: spacing.lg, paddingHorizontal: spacing.lg, gap: spacing.xs },
    bannerIcon: {
      width: 72,
      height: 72,
      borderRadius: 20,
      backgroundColor: colors.accentSoft,
      alignItems: 'center',
      justifyContent: 'center',
      marginBottom: spacing.sm,
    },
    bannerName: { fontSize: 22, fontWeight: '700', color: colors.fg, textAlign: 'center' },
    metaRow: { flexDirection: 'row', flexWrap: 'wrap', justifyContent: 'center', gap: spacing.lg, marginTop: spacing.xs },
    metaItem: { flexDirection: 'row', alignItems: 'center', gap: 4 },
    metaText: { fontSize: 13, color: colors.muted },
    created: { fontSize: 12, color: colors.muted, marginTop: 2 },
    editBtn: { flexDirection: 'row', alignItems: 'center', gap: 6, marginTop: spacing.md, paddingVertical: spacing.xs, paddingHorizontal: spacing.md },
    editText: { fontSize: 14, fontWeight: '600', color: colors.accent },
    joinBtn: { marginTop: spacing.md, paddingHorizontal: spacing['2xl'] },
    joinHint: { fontSize: 14, color: colors.muted, textAlign: 'center', paddingVertical: spacing.md },
  });
}
