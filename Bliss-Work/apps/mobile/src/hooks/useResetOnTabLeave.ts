import { useEffect, useRef } from 'react';
import { useNavigation } from '@react-navigation/native';

/**
 * Runs `reset` when the user leaves THIS bottom-navigation section for another one, so the section is in
 * its default state when they come back (Chats on "Chats", Tasks on "All", ...).
 *
 * It listens to the section's own `blur` event on the bottom-tab navigator — the parent of the stack the
 * calling screen lives in — so moving between screens INSIDE the section (Chats -> Mail, opening a chat,
 * a task, a notification's destination) never triggers it: those blur the stack screen, not the tab.
 * The reset runs at the moment of leaving, so whatever the next visit opens (a notification, a deep link,
 * a Home tile with an explicit destination) is applied to an already-fresh section and is never undone.
 *
 * Only UI state belongs in `reset` (selected segment, filters, search, open sheets) — never server data.
 * The section's stack is returned to its first screen by the tab navigator's `popToTopOnBlur` (see AppTabs).
 */
export function useResetOnTabLeave(reset: () => void) {
  const navigation = useNavigation();
  // Always call the latest `reset` without re-subscribing every render.
  const latest = useRef(reset);
  latest.current = reset;

  useEffect(() => {
    const tab = navigation.getParent();
    if (!tab) return undefined;
    return tab.addListener('blur', () => latest.current());
  }, [navigation]);
}
