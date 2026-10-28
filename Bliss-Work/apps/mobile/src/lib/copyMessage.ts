import { Alert, Platform, ToastAndroid } from 'react-native';
import * as Clipboard from 'expo-clipboard';
import { parseChatEnvelope, readablePrefix } from '@taskboard/app/chatEnvelope';

/** The copyable text of a message, or null when there is none (a location card, media, a tombstone). */
export function copyableText(body: string, deletedForAll?: boolean): string | null {
  if (deletedForAll) return null;
  const envelope = parseChatEnvelope(body);
  if (envelope) return envelope.kind === 'fileOffer' ? readablePrefix(body) || null : null;
  return body.trim() ? body : null;
}

/** A short confirmation: a toast on Android, a plain alert elsewhere. */
export function notify(message: string): void {
  if (Platform.OS === 'android') ToastAndroid.show(message, ToastAndroid.SHORT);
  else Alert.alert(message);
}

/** Puts `text` on the clipboard. Resolves whether it worked (a failure already told the user). */
export async function copyMessageText(text: string): Promise<boolean> {
  try {
    await Clipboard.setStringAsync(text);
    return true;
  } catch {
    Alert.alert("Couldn't copy", 'Please try again.');
    return false;
  }
}

/**
 * The menu's Copy: copies a text message and says "Message copied"; for a photo, file, location or deleted
 * message — which have no text to copy — says so plainly instead of doing nothing.
 */
export async function copyMessageWithFeedback(body: string, deletedForAll?: boolean): Promise<void> {
  const text = copyableText(body, deletedForAll);
  if (!text) {
    notify("Only text messages can be copied.");
    return;
  }
  if (await copyMessageText(text)) notify('Message copied');
}
