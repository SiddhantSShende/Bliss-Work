import { useRef, useState } from 'react';
import { Alert } from 'react-native';
import type { NavigationProp } from '@react-navigation/native';
import type { UserDTO } from '@taskboard/shared';
import { useSession } from '@taskboard/app/store/session';
import { useAcknowledgeTask, useAddTaskPeople, useIgnoreTask, useReassignTask, useReviewTask, useTaskSteps, useWithdrawAssignee } from '../../hooks/useTasks';
import { MemberPickerSheet } from '../../components/MemberPickerSheet';
import { roleActions, roleButtons, type RoleButton, type RoleKey, type RoleTarget, type TaskRow } from '../../lib/taskFeed';
import type { TasksStackParamList } from '../../navigation/types';
import { TaskActionsSheet } from './TaskActionsSheet';
import { AssigneePickerSheet, ReviewSheet } from './TaskTargetSheets';

type Nav = NavigationProp<TasksStackParamList>;

/**
 * What tapping around a task does, shared by the Tasks list, the calendar and Task Details.
 *
 * The buttons a task shows depend on the signed-in user's REAL role (see `roleActions`): the
 * assignee's Acknowledge / Ignore (a task just assigned or reassigned to them) then Complete / Leave, or the creator's Withdraw / Write Review / Reassign. Each one is the real
 * backend call — nothing is done locally, and the lists refresh through the existing query
 * invalidation. Leave and Withdraw ask first. When a creator action could apply to several
 * assignees, a picker asks which one.
 */
export function useTaskRowActions(navigation: Nav, opts: { hideOpen?: boolean; onLeft?: () => void } = {}) {
  const me = useSession((s) => s.user?.id);
  const steps = useTaskSteps();
  const acknowledge = useAcknowledgeTask();
  const ignore = useIgnoreTask();
  const withdraw = useWithdrawAssignee();
  const review = useReviewTask();
  const reassign = useReassignTask();
  const addPeople = useAddTaskPeople();

  const [menuRow, setMenuRow] = useState<TaskRow | null>(null);
  const [peopleRow, setPeopleRow] = useState<TaskRow | null>(null);
  const [picker, setPicker] = useState<{ row: TaskRow; kind: 'withdraw' | 'review'; targets: RoleTarget[] } | null>(null);
  const [reviewing, setReviewing] = useState<{ row: TaskRow; target: RoleTarget } | null>(null);
  const [busy, setBusy] = useState<{ taskId: string; key: RoleKey } | null>(null);
  // Set synchronously, before a re-render could disable the button, so a fast double tap sends ONE acknowledgement
  // (or ONE ignore) — and so neither can be started while the other is still under way.
  const responding = useRef(false);

  const buttonsFor = (row: TaskRow): RoleButton[] => roleButtons(roleActions(row, me));
  /** Whether "Add people" is offered for this task (creator, and only while someone is still on it). */
  const canAddFor = (row: TaskRow): boolean => roleActions(row, me).canAdd;
  const busyFor = (row: TaskRow): RoleKey | undefined => (busy && busy.taskId === row.taskId ? busy.key : undefined);

  const open = (row: TaskRow) => {
    setMenuRow(null);
    navigation.navigate('TaskDetail', row.assigned ? { taskId: row.taskId } : { taskId: row.taskId, view: 'sent' });
  };

  const track = (row: TaskRow, key: RoleKey, start: (done: () => void) => void) => {
    setBusy({ taskId: row.taskId, key });
    start(() => setBusy(null));
  };

  const confirmWithdraw = (row: TaskRow, t: RoleTarget) => {
    Alert.alert(`Withdraw ${t.name}?`, 'They will be removed from this task.', [
      { text: 'Cancel', style: 'cancel' },
      {
        text: 'Withdraw',
        style: 'destructive',
        onPress: () => track(row, 'withdraw', (done) => withdraw.mutate({ taskId: row.taskId, userId: t.id }, { onSettled: done })),
      },
    ]);
  };

  /** Run a role button for a task. */
  const run = (row: TaskRow, key: RoleKey) => {
    setMenuRow(null);
    const roles = roleActions(row, me);

    if (key === 'acknowledge') {
      // Only offered to the assignee while the server lets them acknowledge (SENT); the server checks again.
      if (!roles.acknowledge || responding.current) return;
      responding.current = true;
      track(row, key, (done) =>
        acknowledge.mutate(
          { taskId: row.taskId },
          {
            onSettled: () => {
              responding.current = false;
              done();
            },
          },
        ),
      );
      return;
    }

    if (key === 'ignore') {
      // Declining is not undone from here, so it asks first. Only offered while the server lets the assignee ignore.
      if (!roles.ignore || responding.current) return;
      Alert.alert('Ignore this task?', `${row.title}\n\nYou will not be able to work on it, and the person who assigned it is told. It is not deleted.`, [
        { text: 'Cancel', style: 'cancel' },
        {
          text: 'Ignore',
          style: 'destructive',
          onPress: () => {
            if (responding.current) return;
            responding.current = true;
            track(row, key, (done) =>
              ignore.mutate(
                { taskId: row.taskId },
                {
                  onSettled: () => {
                    responding.current = false;
                    done();
                  },
                },
              ),
            );
          },
        },
      ]);
      return;
    }

    // Complete / Leave are not offered while an acknowledgement or ignore is under way.
    if (responding.current) return;

    if (key === 'complete' || key === 'leave') {
      const list = roles[key];
      if (!list) return;
      const go = () =>
        track(row, key, (done) =>
          steps.mutate(
            { taskId: row.taskId, steps: list },
            {
              onSuccess: () => {
                if (key === 'leave') opts.onLeft?.();
              },
              onSettled: done,
            },
          ),
        );
      if (key === 'leave') {
        Alert.alert('Leave this task?', row.title, [
          { text: 'Cancel', style: 'cancel' },
          { text: 'Leave', style: 'destructive', onPress: go },
        ]);
      } else go();
      return;
    }

    if (key === 'withdraw') {
      if (roles.withdraw.length === 1) confirmWithdraw(row, roles.withdraw[0]!);
      else if (roles.withdraw.length > 1) setPicker({ row, kind: 'withdraw', targets: roles.withdraw });
      return;
    }

    if (key === 'reassign') {
      // Only offered to the creator of a completed task; the server checks both again.
      if (!roles.reassign) return;
      Alert.alert('Reassign this task?', `${row.title}\n\nIt goes back to the people who completed it.`, [
        { text: 'Cancel', style: 'cancel' },
        { text: 'Reassign', onPress: () => track(row, 'reassign', (done) => reassign.mutate({ taskId: row.taskId }, { onSettled: done })) },
      ]);
      return;
    }

    if (roles.review.length === 1) setReviewing({ row, target: roles.review[0]! });
    else if (roles.review.length > 1) setPicker({ row, kind: 'review', targets: roles.review });
  };

  const sheets = (
    <>
      <TaskActionsSheet
        row={menuRow}
        buttons={menuRow ? buttonsFor(menuRow) : []}
        canAdd={menuRow ? canAddFor(menuRow) : false}
        onClose={() => setMenuRow(null)}
        onOpen={open}
        hideOpen={opts.hideOpen}
        onButton={run}
        onAddPeople={(r) => {
          setMenuRow(null);
          setPeopleRow(r);
        }}
      />
      <AssigneePickerSheet
        visible={picker !== null}
        title={picker?.kind === 'withdraw' ? 'Withdraw' : 'Write Review'}
        targets={picker?.targets ?? []}
        onClose={() => setPicker(null)}
        onPick={(t) => {
          const p = picker;
          setPicker(null);
          if (!p) return;
          if (p.kind === 'withdraw') confirmWithdraw(p.row, t);
          else setReviewing({ row: p.row, target: t });
        }}
      />
      <ReviewSheet
        target={reviewing?.target ?? null}
        saving={review.isPending}
        onClose={() => setReviewing(null)}
        onSave={(text, rating) => {
          const r = reviewing;
          if (!r) return;
          review.mutate({ taskId: r.row.taskId, assigneeId: r.target.id, text, rating }, { onSuccess: () => setReviewing(null) });
        }}
      />
      <MemberPickerSheet
        visible={peopleRow !== null}
        onClose={() => setPeopleRow(null)}
        title="Add people"
        // The task's CURRENT assignees (from my sent list, or the participants of a task I sent to myself): never offered twice.
        alreadyIds={peopleRow?.sent ? peopleRow.sent.assignees.map((a) => a.assigneeId) : (peopleRow?.assigned?.participants ?? []).map((p) => p.userId)}
        includeMe
        alreadyLabel="Already on this task"
        confirmLabel={(n) => (n > 1 ? `Add ${n} people` : 'Add person')}
        onConfirm={(users: UserDTO[]) => {
          const row = peopleRow;
          if (row) addPeople.mutate({ taskId: row.taskId, userIds: users.map((u) => u.id) });
        }}
      />
    </>
  );

  return { open, run, buttonsFor, canAddFor, busyFor, setMenuRow, addPeople: setPeopleRow, sheets };
}
