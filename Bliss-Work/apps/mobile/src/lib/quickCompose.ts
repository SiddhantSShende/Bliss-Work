import type { QuickMode } from '../quick/quickLinks';

/** Placeholder of Quick Access's message box, per tab. */
export const QUICK_PLACEHOLDER: Record<QuickMode, string> = {
  chat: 'Write a message...',
  channel: 'Write a channel message...',
  task: 'Enter task title...',
};

/** Accessibility name of the message box, per tab. */
export const QUICK_INPUT_LABEL: Record<QuickMode, string> = {
  chat: 'Message',
  channel: 'Channel message',
  task: 'Task title and description',
};

/** Said when someone taps a recipient with nothing written: nothing is sent. */
export const QUICK_EMPTY_HINT: Record<QuickMode, string> = {
  chat: 'Write a message first.',
  channel: 'Write a message first.',
  task: 'Enter a task title first.',
};

/** Nothing is sent for an empty or whitespace-only box. */
export const canSendQuickText = (text: string): boolean => text.trim().length > 0;

/** The task title limit the New Task form enforces (its Title field's maxLength). */
export const QUICK_TASK_TITLE_MAX = 200;

export type QuickTaskText = { ok: true; title: string; description: string } | { ok: false; reason: 'empty' | 'title-too-long' };

/**
 * One box feeds a task that needs a title AND a description: the first line is the title, whatever follows is the
 * description (optional). Nothing is dropped: a title that is too long is refused with a reason (the person adds a
 * line break after the title) instead of being cut.
 */
export function parseQuickTaskText(text: string): QuickTaskText {
  const trimmed = text.trim();
  if (!trimmed) return { ok: false, reason: 'empty' };
  const lineEnd = trimmed.search(/\r?\n/);
  const title = (lineEnd === -1 ? trimmed : trimmed.slice(0, lineEnd)).trim();
  const description = lineEnd === -1 ? '' : trimmed.slice(lineEnd).trim();
  if (title.length > QUICK_TASK_TITLE_MAX) return { ok: false, reason: 'title-too-long' };
  return { ok: true, title, description };
}

/** What the person is told when the task text cannot be used. */
export function quickTaskTextProblem(reason: 'empty' | 'title-too-long'): string {
  return reason === 'empty'
    ? 'Enter a task title first.'
    : `The first line is the title (up to ${QUICK_TASK_TITLE_MAX} characters). Add a line break after it for the details.`;
}
