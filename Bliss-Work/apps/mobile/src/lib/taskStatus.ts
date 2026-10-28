import type { AssigneeStatus } from '@taskboard/shared';
import type { ThemeColors } from '../constants/theme';

/** What each assignee status is called in the UI — shared by the Tasks screens and Home's Recent Tasks. */
export const STATUS_LABEL: Record<AssigneeStatus, string> = {
  SENT: 'Awaiting response',
  ACKNOWLEDGED: 'Acknowledged',
  COMPLETED: 'Completed',
  IGNORED: 'Ignored',
  LEFT: 'Left',
  MISSED: 'Missed',
};

/** The colour a status badge is drawn in, from the active theme's own tokens. */
export function statusTone(status: AssigneeStatus, colors: ThemeColors): string {
  switch (status) {
    case 'SENT':
      return colors.warning;
    case 'ACKNOWLEDGED':
      return colors.accent;
    case 'COMPLETED':
      return colors.success;
    case 'MISSED':
      return colors.danger;
    default:
      return colors.muted;
  }
}
