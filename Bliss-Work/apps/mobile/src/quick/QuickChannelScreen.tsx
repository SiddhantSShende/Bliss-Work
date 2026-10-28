import { useMemo, useRef, useState } from 'react';
import { Hash, Lock, Users } from 'lucide-react-native';
import { ActivityIndicator, FlatList, StyleSheet, Text, View } from 'react-native';
import { useQueryClient } from '@tanstack/react-query';
import type { ChannelDTO } from '@taskboard/shared';
import { useRuntime } from '@taskboard/app/lib/runtime';
import { useChannels } from '../hooks/useChannels';
import { qk } from '../hooks/queryKeys';
import { channelResultSubtitle } from '../lib/quickRows';
import { EmptyState } from '../components/EmptyState';
import { ListEmpty } from '../components/QueryState';
import { QUICK_EMPTY_HINT, QUICK_INPUT_LABEL, QUICK_PLACEHOLDER } from '../lib/quickCompose';
import { spacing, type ThemeColors } from '../constants/theme';
import { useThemeColors } from '../theme/ThemeProvider';
import { QuickInputRow } from './QuickCompose';
import { QUICK_LEAD, QuickRow, QuickSeparator } from './QuickRow';
import { QuickDone, QuickFrame, quickError } from './QuickShell';

/**
 * Quick Channel (tab "Channel"): the message box, and right below it YOUR channels (the same `api.channels()` list the
 * Channels tab shows — private channels appear only if you're a member). Tapping a channel sends what is written to
 * it with `api.sendChannelMessage` — there is no Send button and no second screen. An empty box sends nothing.
 * Success is shown, and the text cleared, only after the backend confirms; a failure keeps the text.
 */
export function QuickChannelScreen({ onDone }: { onDone: () => void }) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const { api } = useRuntime();
  const qc = useQueryClient();
  const { data: channels = [], isLoading, isError, error: loadError, refetch } = useChannels();
  const [draft, setDraft] = useState('');
  const [sendingId, setSendingId] = useState<string | null>(null);
  // `sendingId` is state (async): this ref closes the double-tap window so one tap can never send twice.
  const inFlight = useRef(false);
  const [sentTo, setSentTo] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const send = async (channel: ChannelDTO) => {
    if (inFlight.current) return;
    const body = draft.trim();
    if (!body) {
      setError(QUICK_EMPTY_HINT.channel);
      return;
    }
    inFlight.current = true;
    setSendingId(channel.id);
    setError(null);
    try {
      await api.sendChannelMessage(channel.id, body);
      void qc.invalidateQueries({ queryKey: qk.channels });
      void qc.invalidateQueries({ queryKey: qk.channelMessages(channel.id) });
      setDraft('');
      setSentTo(channel.name);
    } catch (e) {
      setError(quickError(e));
    } finally {
      inFlight.current = false;
      setSendingId(null);
    }
  };

  return (
    <QuickFrame title="Quick Channel" onBack={onDone}>
      <QuickInputRow
        value={draft}
        onChangeText={(t) => {
          setDraft(t);
          if (error) setError(null);
        }}
        placeholder={QUICK_PLACEHOLDER.channel}
        accessibilityLabel={QUICK_INPUT_LABEL.channel}
        error={error}
      />
      <Text style={styles.section}>Channels</Text>
      <FlatList
        data={channels}
        keyExtractor={(c) => c.id}
        keyboardShouldPersistTaps="handled"
        style={styles.list}
        extraData={sendingId}
        ListEmptyComponent={
          <ListEmpty
            isLoading={isLoading}
            isError={isError && channels.length === 0}
            error={loadError}
            onRetry={() => void refetch()}
            errorTitle="Unable to load channels"
            loadingLabel="Loading channels..."
            empty={<EmptyState icon={Hash} title="You're not in any channels yet" />}
          />
        }
        ItemSeparatorComponent={QuickSeparator}
        renderItem={({ item }) => (
          <QuickRow
            role="button"
            selected={sendingId === item.id}
            onPress={() => void send(item)}
            lead={<View style={styles.icon}>{item.isLocked ? <Lock size={22} color="#FFFFFF" /> : <Users size={22} color="#FFFFFF" />}</View>}
            title={item.name}
            subtitle={channelResultSubtitle(item)}
            trailing={sendingId === item.id ? <ActivityIndicator color={colors.accent} /> : undefined}
          />
        )}
      />
      <QuickDone visible={sentTo !== null} message={`Message sent to #${sentTo ?? ''}`} anotherLabel="Send another" onDone={onDone} onAnother={() => setSentTo(null)} />
    </QuickFrame>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    section: { paddingHorizontal: spacing.lg, paddingBottom: spacing.xs, fontSize: 12, fontWeight: '700', color: colors.muted, textTransform: 'uppercase', letterSpacing: 0.5 },
    list: { flex: 1 },
    // Channels read as a group: a solid violet circle, distinct from the green of chats and tasks.
    icon: { width: QUICK_LEAD, height: QUICK_LEAD, borderRadius: QUICK_LEAD / 2, backgroundColor: '#5B4BC4', alignItems: 'center', justifyContent: 'center' },
  });
}
