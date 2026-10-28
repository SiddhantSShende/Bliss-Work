import { StyleSheet } from 'react-native';
import { act, create, type ReactTestInstance } from 'react-test-renderer';
import type { StickyTaskDTO, TaskAction } from '@taskboard/shared';
import { buildTaskRows, roleActions, roleButtons, type RoleButton, type RoleKey, type TaskRow } from '../../../lib/taskFeed';
import { TaskCard } from '../TaskCard';
import { SegmentedTabs } from '../../../components/SegmentedTabs';

// The icon library ships ESM only; the icons are not what is under test.
jest.mock('lucide-react-native', () => new Proxy({}, { get: () => () => null }));
// The glass surface needs the app's providers; the card's own behaviour is under test.
jest.mock('../../../theme/ThemeProvider', () => {
  const colors = require('../../../theme/themes').paletteFor('dominant', 'dark');
  return { useThemeColors: () => colors, useAppTheme: () => ({ colors, isDark: true, family: 'dominant', mode: 'dark' }) };
});
jest.mock('../../../components/glass/GlassSurface', () => {
  const { View } = require('react-native');
  return { GlassSurface: ({ children, style }: { children: unknown; style?: unknown }) => <View style={style as never}>{children}</View> };
});

const ME = 'me';
const task = (over: Partial<StickyTaskDTO> = {}, actions: TaskAction[] = ['COMPLETE', 'LEAVE']): StickyTaskDTO => ({
  taskId: '00000000-0000-4000-8000-000000000001', orgId: 'o', title: 'Review the Q4 compliance report', description: 'Check the evidence folder',
  senderId: '00000000-0000-4000-8000-000000000002', senderUsername: 'siddhant', senderDisplayName: 'Siddhant Shende', myStatus: 'ACKNOWLEDGED',
  actions, statusVersion: 1, assignedAt: '2026-10-05T10:00:00Z', acknowledgedAt: null, participants: [], deadlineAt: '2026-10-06T16:00:00Z', ...over,
});
const rowOf = (t: StickyTaskDTO) => buildTaskRows([t], [], ME)[0]!;
const sentRow = (statuses: ('SENT' | 'ACKNOWLEDGED' | 'COMPLETED')[]) =>
  buildTaskRows([], [{
    taskId: '00000000-0000-4000-8000-000000000009', title: 'Onboard analyst', description: '', createdAt: '2026-10-05T10:00:00Z', participants: [],
    assignees: statuses.map((status, i) => ({ assigneeId: `u${i}`, assigneeUsername: `u${i}`, status })),
  }], ME)[0]!;

/** Render a card with the buttons derived the same way the screens derive them. */
function render(row: TaskRow, over: Partial<Parameters<typeof TaskCard>[0]> = {}) {
  const handlers = { onOpen: jest.fn(), onMenu: jest.fn(), onButton: jest.fn() };
  const buttons = roleButtons(roleActions(row, ME));
  let r!: ReturnType<typeof create>;
  act(() => {
    r = create(<TaskCard row={row} buttons={buttons} {...handlers} {...over} />);
  });
  return { r, ...handlers };
}
const byLabel = (r: ReturnType<typeof create>, label: string): ReactTestInstance | undefined =>
  r.root.findAll((n) => n.props.accessibilityLabel === label && typeof n.props.onPress === 'function')[0];
const texts = (r: ReturnType<typeof create>) => r.root.findAllByType('Text' as never).map((t) => [t.props.children].flat().join(''));
const buttonLabels = (r: ReturnType<typeof create>, title: string) =>
  r.root.findAll((n) => typeof n.props.accessibilityLabel === 'string' && n.props.accessibilityLabel.endsWith(` task ${title}`) && typeof n.props.onPress === 'function').map((n) => n.props.accessibilityLabel.replace(` task ${title}`, ''));

describe('TaskCard', () => {
  it('shows the real fields: title, who it is from, status, description, dates', () => {
    const { r } = render(rowOf(task()));
    const t = texts(r).join('|');
    expect(t).toContain('Review the Q4 compliance report');
    expect(t).toContain('from Siddhant Shende');
    expect(t).toContain('Acknowledged');
    expect(t).toContain('Check the evidence folder');
    expect(t).toContain('Assigned');
    expect(t).toContain('Due');
  });

  describe('as the ASSIGNEE', () => {
    it('sees Complete and Leave, and each fires its action', () => {
      const { r, onButton } = render(rowOf(task()));
      act(() => byLabel(r, 'Complete task Review the Q4 compliance report')!.props.onPress());
      act(() => byLabel(r, 'Leave task Review the Q4 compliance report')!.props.onPress());
      expect(onButton).toHaveBeenNthCalledWith(1, expect.objectContaining({ taskId: '00000000-0000-4000-8000-000000000001' }), 'complete');
      expect(onButton).toHaveBeenNthCalledWith(2, expect.anything(), 'leave');
    });
    it('of a NEW task sees Acknowledge and Ignore — not Complete/Leave yet, and never Withdraw or Write Review', () => {
      const { r, onButton } = render(rowOf(task({ myStatus: 'SENT' }, ['ACKNOWLEDGE', 'IGNORE'])));
      expect(buttonLabels(r, 'Review the Q4 compliance report')).toEqual(['Acknowledge', 'Ignore']);
      const t = texts(r).join('|');
      for (const banned of ['Complete', 'Leave', 'Withdraw', 'Write Review']) expect(t).not.toContain(banned);
      act(() => byLabel(r, 'Acknowledge task Review the Q4 compliance report')!.props.onPress());
      act(() => byLabel(r, 'Ignore task Review the Q4 compliance report')!.props.onPress());
      expect(onButton).toHaveBeenNthCalledWith(1, expect.objectContaining({ taskId: '00000000-0000-4000-8000-000000000001' }), 'acknowledge');
      expect(onButton).toHaveBeenNthCalledWith(2, expect.anything(), 'ignore');
    });
    it('sees no buttons for a finished task', () => {
      const { r } = render(rowOf(task({ myStatus: 'COMPLETED' }, [])));
      expect(buttonLabels(r, 'Review the Q4 compliance report')).toEqual([]);
    });
  });

  describe('as the CREATOR', () => {
    it('sees Withdraw while an assignee is still open, and no Write Review yet', () => {
      const { r } = render(sentRow(['SENT']));
      expect(buttonLabels(r, 'Onboard analyst')).toEqual(['Withdraw']);
    });
    it('sees Withdraw and Write Review once one assignee has completed — never Complete or Leave', () => {
      const { r, onButton } = render(sentRow(['SENT', 'COMPLETED']));
      expect(buttonLabels(r, 'Onboard analyst')).toEqual(['Withdraw', 'Write Review']);
      act(() => byLabel(r, 'Write Review task Onboard analyst')!.props.onPress());
      expect(onButton).toHaveBeenCalledWith(expect.anything(), 'review');
    });
    it('puts the two buttons in one row of equal width', () => {
      const { r } = render(sentRow(['ACKNOWLEDGED', 'COMPLETED']));
      const [a, b] = ['Withdraw', 'Write Review'].map((l) => byLabel(r, `${l} task Onboard analyst`)!);
      expect(StyleSheet.flatten(a.props.style({ pressed: false })).flex).toBe(1);
      expect(StyleSheet.flatten(b.props.style({ pressed: false })).flex).toBe(1);
      expect(StyleSheet.flatten(a.props.style({ pressed: false })).minHeight).toBe(StyleSheet.flatten(b.props.style({ pressed: false })).minHeight);
    });
    it('shows "to …" and progress for a task I created', () => {
      const { r } = render(sentRow(['COMPLETED', 'SENT']));
      const t = texts(r).join('|');
      expect(t).toContain('to u0, u1');
      expect(t).toContain('1/2 done');
      expect(t).toContain('Created');
    });
  });

  describe('a task reassigned to me', () => {
    const reassigned = (over: Partial<StickyTaskDTO> = {}, actions: TaskAction[] = ['ACKNOWLEDGE', 'IGNORE']) =>
      rowOf(task({ myStatus: 'SENT', reassignCount: 1, reassignedAt: '2026-10-06T09:00:00Z', ...over }, actions));
    const TITLE = 'Review the Q4 compliance report';

    it('shows Acknowledge (first) with a Reassigned badge, and tapping it fires the acknowledge action', () => {
      const row = reassigned();
      const { r, onButton } = render(row);
      expect(buttonLabels(r, TITLE)).toEqual(['Acknowledge', 'Ignore']);
      expect(texts(r)).toContain('Reassigned');
      act(() => byLabel(r, `Acknowledge task ${TITLE}`)!.props.onPress());
      expect(onButton).toHaveBeenCalledWith(row, 'acknowledge');
    });
    it('Ignore on a reassigned task fires the ignore action', () => {
      const row = reassigned();
      const { r, onButton } = render(row);
      act(() => byLabel(r, `Ignore task ${TITLE}`)!.props.onPress());
      expect(onButton).toHaveBeenCalledWith(row, 'ignore');
    });
    it('draws Acknowledge as the filled primary button and Ignore as the outlined one', () => {
      const { r } = render(reassigned());
      const ack = StyleSheet.flatten(byLabel(r, `Acknowledge task ${TITLE}`)!.props.style({ pressed: false }));
      const ign = StyleSheet.flatten(byLabel(r, `Ignore task ${TITLE}`)!.props.style({ pressed: false }));
      expect(ack.backgroundColor).not.toBe(ign.backgroundColor);
    });
    it('once acknowledged, drops the button and shows "Acknowledged" plus "Reassignment acknowledged"', () => {
      const { r } = render(reassigned({ myStatus: 'ACKNOWLEDGED', acknowledgedAt: '2026-10-06T09:30:00Z' }, ['COMPLETE', 'LEAVE']));
      expect(buttonLabels(r, TITLE)).toEqual(['Complete', 'Leave']);
      const t = texts(r);
      expect(t).toContain('Acknowledged');
      expect(t).toContain('Reassignment acknowledged');
      expect(t).not.toContain('Reassigned');
    });
    it('a task that was only assigned (never reassigned) gets the same two buttons but no Reassigned badge', () => {
      const { r } = render(rowOf(task({ myStatus: 'SENT' }, ['ACKNOWLEDGE', 'IGNORE'])));
      expect(buttonLabels(r, TITLE)).toEqual(['Acknowledge', 'Ignore']);
      expect(texts(r).join('|')).not.toContain('Reassign');
    });
    it('a reassigned task still gets both buttons when the server is too old to send reassignCount (only the badge is lost)', () => {
      const { r } = render(reassigned({ reassignCount: undefined, reassignedAt: undefined }));
      expect(buttonLabels(r, TITLE)).toEqual(['Acknowledge', 'Ignore']);
      expect(texts(r)).not.toContain('Reassigned');
    });
    it('does not offer Acknowledge or Ignore to the creator of the task (a row from the sent list)', () => {
      const { r } = render(sentRow(['SENT']));
      expect(buttonLabels(r, 'Onboard analyst')).not.toContain('Acknowledge');
      expect(buttonLabels(r, 'Onboard analyst')).not.toContain('Ignore');
    });
    it('shows a spinner on Ignore while it is under way and disables the other button too', () => {
      const { r } = render(reassigned(), { busy: 'ignore' });
      for (const l of ['Acknowledge', 'Ignore']) {
        const btn = r.root.findAll((n) => n.props.accessibilityLabel === `${l} task ${TITLE}` && 'disabled' in n.props)[0];
        expect(btn?.props.disabled).toBe(true);
      }
      expect(r.root.findAllByType('ActivityIndicator' as never).length).toBe(1);
    });
    it('shows a spinner on Acknowledge while it is under way and disables every button on the card', () => {
      const { r } = render(reassigned(), { busy: 'acknowledge' });
      for (const l of ['Acknowledge', 'Ignore']) {
        const btn = r.root.findAll((n) => n.props.accessibilityLabel === `${l} task ${TITLE}` && 'disabled' in n.props)[0];
        expect(btn?.props.disabled).toBe(true);
      }
      expect(r.root.findAllByType('ActivityIndicator' as never).length).toBe(1);
    });
  });

  it('disables its buttons while one action is in flight', () => {
    const { r } = render(rowOf(task()), { busy: 'complete' });
    const btn = r.root.findAll((n) => n.props.accessibilityLabel === 'Leave task Review the Q4 compliance report' && 'disabled' in n.props)[0];
    expect(btn?.props.disabled).toBe(true);
  });
  it('opens on tap and shows the actions on the ⋮ button or a long press', () => {
    const row = rowOf(task());
    const { r, onOpen, onMenu } = render(row);
    const card = r.root.findAll((n) => typeof n.props.onLongPress === 'function')[0]!;
    act(() => card.props.onPress());
    act(() => card.props.onLongPress());
    act(() => byLabel(r, 'Task actions')!.props.onPress());
    expect(onOpen).toHaveBeenCalledWith(row);
    expect(onMenu).toHaveBeenCalledTimes(2);
  });
  it('cuts a very long title and description at two lines instead of stretching the card', () => {
    const long = 'Very long task title '.repeat(20);
    const { r } = render(rowOf(task({ title: long, description: long })));
    const clamped = r.root.findAllByType('Text' as never).filter((t) => t.props.numberOfLines === 2);
    expect(clamped.length).toBeGreaterThanOrEqual(2);
  });
});

describe('SegmentedTabs', () => {
  it('marks the active segment, and tapping another reports it', () => {
    const onChange = jest.fn();
    let r!: ReturnType<typeof create>;
    act(() => {
      r = create(<SegmentedTabs tabs={[{ key: 'all', label: 'All' }, { key: 'mine', label: 'My Tasks' }, { key: 'assigned', label: 'Assigned to Me' }]} active="all" onChange={onChange} />);
    });
    const tabs = r.root.findAll((n) => n.props.accessibilityRole === 'tab' && typeof n.props.onPress === 'function');
    expect(tabs).toHaveLength(3);
    expect(tabs[0]!.props.accessibilityState.selected).toBe(true);
    act(() => tabs[2]!.props.onPress());
    expect(onChange).toHaveBeenCalledWith('assigned');
    // every segment is a full-height, equal-width touch target
    expect(StyleSheet.flatten(tabs[1]!.props.style).flex).toBe(1);
  });
});

describe('TaskCard — Reassign and the action rows', () => {
  const labelsOf = (r: ReturnType<typeof create>) => r.root.findAll((n) => typeof n.props.accessibilityLabel === 'string' && n.props.accessibilityLabel.includes(' task ') && typeof n.props.onPress === 'function').map((n) => n.props.accessibilityLabel.split(' task ')[0] as string);
  const completedRow = () => buildTaskRows([], [{ taskId: '00000000-0000-4000-8000-000000000009', title: 'Done thing', description: '', createdAt: '2026-10-05T10:00:00Z', participants: [], assignees: [{ assigneeId: 'u0', assigneeUsername: 'u0', status: 'COMPLETED' }] }], ME)[0]!;
  it('the creator of a completed task gets Write Review and Reassign inside the card, in one even row', () => {
    const { r } = render(completedRow());
    expect(labelsOf(r)).toEqual(['Write Review', 'Reassign']);
    const rows = r.root.findAll((n) => n.props.style && StyleSheet.flatten(n.props.style)?.flexDirection === 'row' && n.findAll((c) => String(c.props.accessibilityLabel ?? '').startsWith('Reassign task')).length > 0);
    expect(rows.length).toBeGreaterThan(0);
  });
  it('pressing Reassign reports the key for that row', () => {
    const row = completedRow();
    const { r, onButton } = render(row);
    act(() => byLabel(r, 'Reassign task Done thing')!.props.onPress());
    expect(onButton).toHaveBeenCalledWith(row, 'reassign');
  });
  it('the assignee of the same finished task sees no Reassign (and nothing else to do)', () => {
    const { r } = render(rowOf(task({ myStatus: 'COMPLETED' }, [])));
    expect(labelsOf(r)).toEqual([]);
  });
  it('draws at most two rows of buttons; the rest stay in the ⋮ sheet', () => {
    const five: RoleButton[] = ['complete', 'leave', 'withdraw', 'review', 'reassign'].map((key) => ({ key: key as RoleKey, label: key }));
    const { r } = render(completedRow(), { buttons: five });
    expect(labelsOf(r)).toEqual(['complete', 'leave', 'withdraw', 'review']);
  });
});
