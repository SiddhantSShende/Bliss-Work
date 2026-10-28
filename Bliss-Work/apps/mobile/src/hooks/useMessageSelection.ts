import { useCallback, useEffect, useMemo, useState } from 'react';
import { Alert } from 'react-native';
import {
  MAX_FORWARD_MESSAGES,
  inConversationOrder,
  isSelectable,
  pruneSelection,
  toggleId,
  type SelectableMessage,
  type SelectionPurpose,
} from '../lib/messageSelection';

/**
 * Multi-message selection for ONE conversation or channel, shared by both conversation screens.
 *
 * `scopeKey` is the conversation/channel id: when it changes (the screen is reused for another chat) the
 * selection is dropped, so a stale tick can never carry over between chats. Ids that disappear (a message
 * deleted meanwhile) or stop being selectable are pruned. The selected messages come back in conversation
 * order, whatever order they were ticked in.
 */
export function useMessageSelection<M extends SelectableMessage>(scopeKey: string, messagesAscending: readonly M[]) {
  const [purpose, setPurpose] = useState<SelectionPurpose | null>(null);
  const [ids, setIds] = useState<string[]>([]);

  const cancel = useCallback(() => {
    setPurpose(null);
    setIds([]);
  }, []);

  useEffect(() => {
    cancel();
  }, [scopeKey, cancel]);

  useEffect(() => {
    if (!purpose) return;
    setIds((prev) => {
      const next = pruneSelection(prev, messagesAscending, purpose);
      return next.length === prev.length ? prev : next;
    });
  }, [messagesAscending, purpose]);

  /** Enter selection mode with `first` already ticked (the message that was long-pressed). */
  const start = useCallback((p: SelectionPurpose, first?: M) => {
    setPurpose(p);
    setIds(first && isSelectable(first, p) ? [first.id] : []);
  }, []);

  const toggle = useCallback(
    (m: M) => {
      if (!purpose || !isSelectable(m, purpose)) return;
      setIds((prev) => {
        if (!prev.includes(m.id) && purpose !== 'delete' && prev.length >= MAX_FORWARD_MESSAGES) {
          Alert.alert('Too many messages', `You can forward up to ${MAX_FORWARD_MESSAGES} messages at once.`);
          return prev;
        }
        return toggleId(prev, m.id);
      });
    },
    [purpose],
  );

  const selected = useMemo(() => inConversationOrder(ids, messagesAscending), [ids, messagesAscending]);

  return {
    active: purpose !== null,
    purpose,
    ids,
    selected,
    /** Derived from the ticked messages themselves, never a separate counter. */
    count: selected.length,
    isSelected: useCallback((id: string) => ids.includes(id), [ids]),
    canSelect: useCallback((m: M) => (purpose ? isSelectable(m, purpose) : false), [purpose]),
    toggle,
    start,
    cancel,
    /** Keep only these ids ticked (after a partial failure: the ones that did not go through). */
    keepOnly: useCallback((keep: readonly string[]) => setIds((prev) => prev.filter((id) => keep.includes(id))), []),
  };
}
