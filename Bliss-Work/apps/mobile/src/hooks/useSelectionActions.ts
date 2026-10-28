import { useCallback, useMemo, useState } from 'react';
import { Alert, type AlertButton } from 'react-native';
import type { ForwardRecipient } from '../lib/forwardRecipients';
import { deleteOptions, type SelectableMessage } from '../lib/messageSelection';
import { useDeleteSelected, useForwardSelected } from './useMessageBulkActions';
import type { useMessageSelection } from './useMessageSelection';

type Selection<M extends SelectableMessage> = ReturnType<typeof useMessageSelection<M>>;

const plural = (n: number) => `${n} ${n === 1 ? 'message' : 'messages'}`;

/**
 * What the selection toolbar's Forward and Delete do, for one conversation/channel — written once for both screens.
 *
 * DELETE decides what to offer from WHO SENT the selected messages (lib/messageSelection.deleteOptions):
 *   all mine → Delete for me / Delete for everyone · all someone else's → Delete for me · mixed → Delete for me.
 * Cancel (or tapping outside the dialog) just returns to the selection, still ticked. A failure never reports
 * success: the messages that did not go through stay ticked so it can be retried.
 *
 * FORWARD opens the recipient sheet over the selection. Closing it leaves the selection exactly as it was; only a
 * fully successful forward clears it, and a failed one keeps both the selection and the batch id (retry-safe).
 */
export function useSelectionActions<M extends SelectableMessage>(opts: {
  scope: { kind: 'chat' | 'channel'; id: string };
  selection: Selection<M>;
  meId: string | undefined;
  /** One line describing a message, for the forward preview ("Priya: Image sent"). */
  describe: (m: M) => string;
}) {
  const { scope, selection, meId, describe } = opts;
  const { deleteForMe, deleteForEveryone } = useDeleteSelected(scope);
  const forwardSelected = useForwardSelected();
  const [busy, setBusy] = useState(false);
  const [forwardOpen, setForwardOpen] = useState(false);
  const { selected, cancel, keepOnly } = selection;

  const runDelete = useCallback(
    async (kind: 'me' | 'everyone') => {
      const ids = selected.map((m) => m.id);
      if (ids.length === 0) return;
      setBusy(true);
      try {
        const res = await (kind === 'me' ? deleteForMe(ids) : deleteForEveryone(ids));
        if (!res) return; // a delete was already running
        if (res.failed.length === 0) {
          cancel();
          return;
        }
        keepOnly(res.failed);
        Alert.alert(
          `${plural(res.failed.length)} couldn't be deleted`,
          kind === 'everyone' ? 'You can only delete your own messages for everyone, and the server may have refused. They are still selected.' : "Please check your connection and try again. They're still selected.",
        );
      } finally {
        setBusy(false);
      }
    },
    [selected, deleteForMe, deleteForEveryone, cancel, keepOnly],
  );

  const requestDelete = useCallback(() => {
    if (selected.length === 0 || busy) return;
    const options = deleteOptions(selected, meId);
    const detail = options.forEveryone
      ? 'Delete for everyone removes them for all participants. Delete for me removes them only from your view.'
      : options.ownership === 'mixed'
        ? 'Your selection includes messages from other people, so they can only be removed from your own view.'
        : 'Messages from other people can only be removed from your own view.';
    const buttons: AlertButton[] = [
      { text: 'Cancel', style: 'cancel' },
      { text: 'Delete for me', onPress: () => void runDelete('me') },
    ];
    if (options.forEveryone) buttons.push({ text: 'Delete for everyone', style: 'destructive', onPress: () => void runDelete('everyone') });
    // cancelable: tapping outside / Back is the same as Cancel — back to the selection, nothing lost.
    Alert.alert(`Delete ${plural(selected.length)}?`, detail, buttons, { cancelable: true });
  }, [selected, busy, meId, runDelete]);

  const confirmForward = useCallback(
    async (recipients: ForwardRecipient[]) => {
      if (selected.length === 0) return;
      setBusy(true);
      try {
        const ok = await forwardSelected(
          selected.map((m) => m.id),
          recipients,
        );
        if (ok) cancel();
      } finally {
        setBusy(false);
      }
    },
    [selected, forwardSelected, cancel],
  );

  const forwardPreview = useMemo(() => selected.map(describe), [selected, describe]);

  return {
    busy,
    requestDelete,
    forwardOpen,
    openForward: useCallback(() => {
      if (selected.length > 0 && !busy) setForwardOpen(true);
    }, [selected.length, busy]),
    closeForward: useCallback(() => setForwardOpen(false), []),
    confirmForward,
    forwardPreview,
  };
}
