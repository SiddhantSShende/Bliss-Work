import { useMemo } from 'react';
import { Users } from 'lucide-react-native';
import { ActivityIndicator, Pressable, StyleSheet, Text, View } from 'react-native';
import { useSession } from '@taskboard/app/store/session';
import { useUserLabels } from '@taskboard/app/lib/userLabel';
import { Avatar } from '../../../components/Avatar';
import { EmptyState } from '../../../components/EmptyState';
import { ErrorState } from '../../../components/QueryState';
import { useChannelRoster } from '../../../hooks/useChannels';
import { spacing, type ThemeColors } from '../../../constants/theme';
import { useThemeColors } from '../../../theme/ThemeProvider';
import { Section } from './Section';

const ROLE_LABEL: Record<string, string> = { owner: 'Owner', admin: 'Admin', member: 'Member' };
/** Members shown inline; the full, searchable, manageable list is the existing Members screen. */
export const MEMBER_PREVIEW = 8;

/**
 * The channel's members, from the real roster (`api.channelRoster`) — the server returns it only to a
 * member of THIS channel and only this channel's rows, so nothing from another channel can appear here.
 * Blocked members are left out, exactly as the Members screen does.
 */
export function MembersSection({ channelId, onSeeAll }: { channelId: string; onSeeAll: () => void }) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const me = useSession((s) => s.user);
  const { data: roster, isLoading, isError, error, refetch } = useChannelRoster(channelId);

  const visible = useMemo(() => (roster ?? []).filter((m) => !m.blocked), [roster]);
  const shown = useMemo(() => visible.slice(0, MEMBER_PREVIEW), [visible]);
  const { nameOf, avatarUrlOf } = useUserLabels(useMemo(() => shown.map((m) => m.userId), [shown]));

  const count = isLoading || isError ? undefined : visible.length;
  return (
    <Section title={count === undefined ? 'Members' : `${count} ${count === 1 ? 'member' : 'members'}`}>
      {isLoading ? (
        <ActivityIndicator color={colors.accent} accessibilityLabel="Loading members" style={styles.pad} />
      ) : isError ? (
        <ErrorState title="Unable to load members" error={error} onRetry={() => void refetch()} />
      ) : visible.length === 0 ? (
        <EmptyState icon={Users} title="No members to show" />
      ) : (
        <View>
          {shown.map((m) => (
            <View key={m.userId} style={styles.row} accessible accessibilityLabel={`${nameOf(m.userId)}, ${ROLE_LABEL[m.role] ?? m.role}`}>
              <Avatar name={nameOf(m.userId)} src={avatarUrlOf(m.userId)} size={40} />
              <View style={styles.text}>
                <Text style={styles.name} numberOfLines={1}>
                  {nameOf(m.userId)}
                  {m.userId === me?.id ? ' (You)' : ''}
                </Text>
                <Text style={styles.role}>{ROLE_LABEL[m.role] ?? m.role}</Text>
              </View>
            </View>
          ))}
          {visible.length > shown.length ? (
            <Pressable onPress={onSeeAll} style={styles.seeAll} accessibilityRole="button" accessibilityLabel={`See all ${visible.length} members`}>
              <Text style={styles.seeAllText}>See all {visible.length} members</Text>
            </Pressable>
          ) : (
            <Pressable onPress={onSeeAll} style={styles.seeAll} accessibilityRole="button" accessibilityLabel="Search and manage members">
              <Text style={styles.seeAllText}>Search & manage members</Text>
            </Pressable>
          )}
        </View>
      )}
    </Section>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    pad: { paddingVertical: spacing.lg },
    row: { flexDirection: 'row', alignItems: 'center', gap: spacing.md, paddingVertical: spacing.sm },
    text: { flex: 1, gap: 2 },
    name: { fontSize: 15, fontWeight: '600', color: colors.fg },
    role: { fontSize: 12, color: colors.muted },
    seeAll: { paddingTop: spacing.md, alignItems: 'center' },
    seeAllText: { fontSize: 14, fontWeight: '600', color: colors.accent },
  });
}
