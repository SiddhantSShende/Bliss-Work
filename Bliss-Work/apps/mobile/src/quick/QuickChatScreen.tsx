import { useMemo, useRef, useState } from 'react';
import { Users } from 'lucide-react-native';
import { ActivityIndicator, FlatList, StyleSheet, Text } from 'react-native';
import { useQueryClient } from '@tanstack/react-query';
import type { UserDTO } from '@taskboard/shared';
import { useRuntime } from '@taskboard/app/lib/runtime';
import { useDirectory } from '../hooks/useDirectory';
import { usePresence } from '../hooks/usePresence';
import { qk } from '../hooks/queryKeys';
import { Avatar } from '../components/Avatar';
import { EmptyState } from '../components/EmptyState';
import { ListEmpty } from '../components/QueryState';
import { QUICK_EMPTY_HINT, QUICK_INPUT_LABEL, QUICK_PLACEHOLDER } from '../lib/quickCompose';
import { spacing, type ThemeColors } from '../constants/theme';
import { useThemeColors } from '../theme/ThemeProvider';
import { QuickInputRow } from './QuickCompose';
import { QUICK_LEAD, QuickRow, QuickSeparator } from './QuickRow';
import { QuickDone, QuickFrame, quickError } from './QuickShell';

/**
 * Quick Chat (tab "Chats"): the message box, and right below it the member list. Tapping a member sends what is
 * written to that member — there is no Send button and no second screen.
 * Real APIs only — the member list is `api.directory()` (same source as Home / Forward / task assignment), and the
 * send is exactly what the normal chat does: `openConversation(peer)` (find-or-create the DM) then
 * `reply(conversationId, body)`. An empty box sends nothing. Success is shown, and the text cleared, only after the
 * backend confirms; a failure keeps the text.
 */
export function QuickChatScreen({ onDone }: { onDone: () => void }) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const { api } = useRuntime();
  const qc = useQueryClient();
  const [draft, setDraft] = useState('');
  const [sendingId, setSendingId] = useState<string | null>(null);
  // `sendingId` is state (async): this ref closes the double-tap window so one tap can never send twice.
  const inFlight = useRef(false);
  const [sentTo, setSentTo] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const { all, filtered, isLoading, isError, error: loadError, refetch } = useDirectory('');
  const online = usePresence(filtered.map((u) => u.id));

  const send = async (peer: UserDTO) => {
    if (inFlight.current) return;
    const body = draft.trim();
    if (!body) {
      setError(QUICK_EMPTY_HINT.chat);
      return;
    }
    inFlight.current = true;
    setSendingId(peer.id);
    setError(null);
    try {
      const { conversationId } = await api.openConversation(peer.id);
      await api.reply(conversationId, body);
      void qc.invalidateQueries({ queryKey: qk.conversations });
      void qc.invalidateQueries({ queryKey: qk.messages(conversationId) });
      setDraft('');
      setSentTo(peer.displayName);
    } catch (e) {
      setError(quickError(e)); // never "sent" unless the backend said so
    } finally {
      inFlight.current = false;
      setSendingId(null);
    }
  };

  return (
    <QuickFrame title="Quick Chat" onBack={onDone}>
      <QuickInputRow
        value={draft}
        onChangeText={(t) => {
          setDraft(t);
          if (error) setError(null);
        }}
        placeholder={QUICK_PLACEHOLDER.chat}
        accessibilityLabel={QUICK_INPUT_LABEL.chat}
        error={error}
      />
      <Text style={styles.section}>Members</Text>
      <FlatList
        data={filtered}
        keyExtractor={(u) => u.id}
        keyboardShouldPersistTaps="handled"
        style={styles.list}
        extraData={sendingId}
        ListEmptyComponent={
          <ListEmpty
            isLoading={isLoading}
            isError={isError && all.length === 0}
            error={loadError}
            onRetry={() => void refetch()}
            errorTitle="Unable to load members"
            loadingLabel="Loading members..."
            empty={<EmptyState icon={Users} title="No other members in this workspace" />}
          />
        }
        ItemSeparatorComponent={QuickSeparator}
        renderItem={({ item }) => (
          <QuickRow
            role="button"
            selected={sendingId === item.id}
            onPress={() => void send(item)}
            lead={<Avatar name={item.displayName} src={item.avatarUrl} size={QUICK_LEAD} online={online.has(item.id)} />}
            title={item.displayName}
            subtitle={online.has(item.id) ? 'Online' : 'Offline'}
            trailing={sendingId === item.id ? <ActivityIndicator color={colors.accent} /> : undefined}
          />
        )}
      />
      <QuickDone visible={sentTo !== null} message={`Message sent to ${sentTo ?? ''}`} anotherLabel="Send another" onDone={onDone} onAnother={() => setSentTo(null)} />
    </QuickFrame>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    section: { paddingHorizontal: spacing.lg, paddingBottom: spacing.xs, fontSize: 12, fontWeight: '700', color: colors.muted, textTransform: 'uppercase', letterSpacing: 0.5 },
    list: { flex: 1 },
  });
}
