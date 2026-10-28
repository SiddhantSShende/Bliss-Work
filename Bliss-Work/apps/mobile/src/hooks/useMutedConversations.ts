import { useCallback, useSyncExternalStore } from 'react';
import { mutedSnapshot, subscribeMuted, toggleConversationMuted } from '../lib/mutedConversations';

/**
 * Per-device "Mute Notifications" for a chat or channel. The state lives in
 * lib/mutedConversations (one store, persisted to AsyncStorage) so every screen that shows
 * the toggle — the header menu and Channel Info — agrees, and so the notification code
 * reads the same list. See that file for why this is per-device.
 */
export function useMutedConversations() {
  const muted = useSyncExternalStore(subscribeMuted, mutedSnapshot, mutedSnapshot);
  const toggle = useCallback((conversationId: string) => void toggleConversationMuted(conversationId), []);
  const isMuted = useCallback((conversationId: string) => muted.includes(conversationId), [muted]);
  return { isMuted, toggle };
}
