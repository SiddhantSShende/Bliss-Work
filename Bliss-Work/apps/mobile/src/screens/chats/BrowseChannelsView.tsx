import { useMemo } from 'react';
import { Hash, Users } from 'lucide-react-native';
import { Alert, FlatList, StyleSheet, Text, View } from 'react-native';
import type { ChannelDTO } from '@taskboard/shared';
import { useBrowseChannels, useJoinChannel } from '../../hooks/useChannels';
import { Button } from '../../components/Button';
import { EmptyState } from '../../components/EmptyState';
import {
  ErrorState,
  ListEmpty,
  friendlyError,
} from '../../components/QueryState';
import { spacing, type ThemeColors } from '../../constants/theme';
import { useThemeColors } from '../../theme/ThemeProvider';
import { padForBar, useBarInset } from '../../navigation/barInset';

/**
 * Browse — the org's open channels the caller has not joined yet (`GET /channels/open`, paged by the
 * server and excluding channels the caller is already in). Tapping Join adds the caller (the same
 * `joinChannel` call the rest of the app uses) and opens the channel. Search filters the rows loaded
 * so far; more load as the list is scrolled.
 */
export function BrowseChannelsView({
  navigation,
  query = '',
}: {
  navigation: any;
  query?: string;
}) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const barInset = useBarInset();
  const browse = useBrowseChannels();
  const join = useJoinChannel();

  const channels = useMemo(
    () => browse.data?.pages.flat() ?? [],
    [browse.data],
  );
  const needle = query.trim().toLowerCase();
  const rows = useMemo(
    () =>
      needle
        ? channels.filter(c => c.name.toLowerCase().includes(needle))
        : channels,
    [channels, needle],
  );

  const onJoin = (channel: ChannelDTO) => {
    if (join.isPending) return;
    join.mutate(channel.id, {
      onSuccess: () =>
        navigation.navigate('ChannelConversation', {
          channelId: channel.id,
          channelName: channel.name,
        }),
      onError: error =>
        Alert.alert(`Couldn't join #${channel.name}`, friendlyError(error)),
    });
  };

  return (
    <FlatList
      data={rows}
      keyExtractor={c => c.id}
      refreshing={browse.isRefetching && !browse.isFetchingNextPage}
      onRefresh={() => void browse.refetch()}
      contentContainerStyle={padForBar(styles.list, barInset)}
      onEndReached={() =>
        browse.hasNextPage &&
        !browse.isFetchingNextPage &&
        void browse.fetchNextPage()
      }
      onEndReachedThreshold={0.4}
      ListEmptyComponent={
        <ListEmpty
          isLoading={browse.isLoading}
          isError={browse.isError && channels.length === 0}
          error={browse.error}
          onRetry={() => void browse.refetch()}
          errorTitle="Couldn't load open channels"
          loadingLabel="Loading open channels..."
          empty={
            needle ? (
              <EmptyState
                icon={Hash}
                title="No matching channels"
                subtitle={
                  browse.hasNextPage
                    ? 'Scroll to load more channels, or try another search.'
                    : undefined
                }
              />
            ) : (
              <EmptyState
                icon={Hash}
                title="No open channels to join"
                subtitle="Open channels created by your teammates will show up here."
              />
            )
          }
        />
      }
      ListFooterComponent={
        browse.isError && channels.length > 0 ? (
          <ErrorState
            title="Couldn't load more channels"
            error={browse.error}
            onRetry={() =>
              void (browse.hasNextPage
                ? browse.fetchNextPage()
                : browse.refetch())
            }
          />
        ) : browse.isFetchingNextPage ? (
          <Text style={styles.footer}>Loading more...</Text>
        ) : null
      }
      renderItem={({ item }) => (
        <View style={styles.row}>
          <View style={styles.iconWrap}>
            <Hash size={18} color={colors.accent} />
          </View>
          <View style={styles.rowText}>
            <Text style={styles.name} numberOfLines={1}>
              {item.name}
            </Text>
            <View style={styles.meta}>
              <Users size={12} color={colors.muted} />
              <Text style={styles.metaText}>
                {item.memberCount}{' '}
                {item.memberCount === 1 ? 'member' : 'members'}
              </Text>
            </View>
          </View>
          <Button
            title="Join"
            onPress={() => onJoin(item)}
            loading={join.isPending && join.variables === item.id}
            disabled={join.isPending}
            style={styles.joinButton}
          />
        </View>
      )}
    />
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    list: { paddingBottom: spacing['2xl'] },
    row: {
      flexDirection: 'row',
      alignItems: 'center',
      gap: spacing.md,
      paddingHorizontal: spacing.lg,
      paddingVertical: spacing.md,
    },
    iconWrap: {
      width: 44,
      height: 44,
      borderRadius: 22,
      backgroundColor: colors.accentSoft,
      alignItems: 'center',
      justifyContent: 'center',
    },
    rowText: { flex: 1, gap: 4 },
    name: { fontSize: 15, fontWeight: '600', color: colors.fg },
    meta: { flexDirection: 'row', alignItems: 'center', gap: 4 },
    metaText: { fontSize: 12, color: colors.muted },
    joinButton: { paddingHorizontal: spacing.lg, minWidth: 72 },
    footer: {
      textAlign: 'center',
      color: colors.muted,
      fontSize: 13,
      padding: spacing.md,
    },
  });
}
