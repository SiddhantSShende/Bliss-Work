import { useMemo, useRef, useState } from 'react';
import { Users } from 'lucide-react-native';
import { ActivityIndicator, FlatList, StyleSheet, Text } from 'react-native';
import type { UserDTO } from '@taskboard/shared';
import { useDirectory } from '../hooks/useDirectory';
import { useCreateTask } from '../hooks/useTasks';
import { Avatar } from '../components/Avatar';
import { EmptyState } from '../components/EmptyState';
import { ListEmpty } from '../components/QueryState';
import { QUICK_INPUT_LABEL, QUICK_PLACEHOLDER, parseQuickTaskText, quickTaskTextProblem } from '../lib/quickCompose';
import { buildTaskRequest, emptyDraft } from '../lib/taskCompose';
import { spacing, type ThemeColors } from '../constants/theme';
import { useThemeColors } from '../theme/ThemeProvider';
import { QuickInputRow } from './QuickCompose';
import { QUICK_LEAD, QuickRow, QuickSeparator } from './QuickRow';
import { QuickDone, QuickFrame, quickError } from './QuickShell';

/**
 * Quick Task (tab "Task"): the task title, and right below it the members who can be assigned. Tapping a member
 * creates the task for them — there is no Send button and no second screen. The box is the TITLE (the first line);
 * any further lines become the description (see lib/quickCompose), so nothing typed is dropped, and the task's
 * description stays optional exactly as in the New Task form.
 * It submits the very same `api.createTask` the Tasks tab's New Task form does (`useCreateTask` + `buildTaskRequest`,
 * allocation NOW = assigned immediately); the members list is the same `api.directory()` the rest of the app assigns
 * from. An empty or over-long title creates nothing. A task is reported created, and the text cleared, only after
 * the API answered; on failure (no internet included) the text is kept.
 */
export function QuickTaskScreen({ onDone }: { onDone: () => void }) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const create = useCreateTask();
  const [text, setText] = useState('');
  const [sendingId, setSendingId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [created, setCreated] = useState<string | null>(null);
  // Closes the double-tap window before `create.isPending` has re-rendered.
  const inFlight = useRef(false);
  const { all, filtered, isLoading, isError, error: loadError, refetch } = useDirectory('', { includeMe: true });

  const send = (assignee: UserDTO) => {
    if (inFlight.current || create.isPending) return;
    const parsed = parseQuickTaskText(text);
    if (!parsed.ok) {
      setError(quickTaskTextProblem(parsed.reason));
      return;
    }
    inFlight.current = true;
    setSendingId(assignee.id);
    setError(null);
    create.mutate(buildTaskRequest({ ...emptyDraft(), title: parsed.title, description: parsed.description, peopleIds: [assignee.id] }), {
      onSuccess: () => {
        setText('');
        setCreated(`Task sent to ${assignee.displayName}`);
      },
      onError: (e) => setError(quickError(e)),
      onSettled: () => {
        inFlight.current = false;
        setSendingId(null);
      },
    });
  };

  return (
    <QuickFrame title="New Task" onBack={onDone}>
      <QuickInputRow
        value={text}
        onChangeText={(t) => {
          setText(t);
          if (error) setError(null);
        }}
        placeholder={QUICK_PLACEHOLDER.task}
        accessibilityLabel={QUICK_INPUT_LABEL.task}
        error={error}
      />
      <Text style={styles.section}>Assign to</Text>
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
            empty={<EmptyState icon={Users} title="No members in this workspace" />}
          />
        }
        ItemSeparatorComponent={QuickSeparator}
        renderItem={({ item }) => (
          <QuickRow
            role="button"
            selected={sendingId === item.id}
            onPress={() => send(item)}
            lead={<Avatar name={item.displayName} src={item.avatarUrl} size={QUICK_LEAD} />}
            title={item.displayName}
            trailing={sendingId === item.id ? <ActivityIndicator color={colors.accent} /> : undefined}
          />
        )}
      />
      <QuickDone visible={created !== null} message={created ?? ''} anotherLabel="New task" onDone={onDone} onAnother={() => setCreated(null)} />
    </QuickFrame>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    section: { paddingHorizontal: spacing.lg, paddingBottom: spacing.xs, fontSize: 12, fontWeight: '700', color: colors.muted, textTransform: 'uppercase', letterSpacing: 0.5 },
    list: { flex: 1 },
  });
}
