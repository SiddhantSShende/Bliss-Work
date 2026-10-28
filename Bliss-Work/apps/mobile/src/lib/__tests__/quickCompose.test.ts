import { QUICK_EMPTY_HINT, QUICK_PLACEHOLDER, QUICK_TASK_TITLE_MAX, canSendQuickText, parseQuickTaskText, quickTaskTextProblem } from '../quickCompose';

describe('Quick Access message box', () => {
  it('has the placeholder each tab asks for', () => {
    expect(QUICK_PLACEHOLDER).toEqual({
      chat: 'Write a message...',
      channel: 'Write a channel message...',
      task: 'Enter task title...',
    });
  });

  it('says what is missing when a recipient is tapped with nothing written', () => {
    expect(QUICK_EMPTY_HINT).toEqual({ chat: 'Write a message first.', channel: 'Write a message first.', task: 'Enter a task title first.' });
  });

  it('cannot send an empty or whitespace-only box', () => {
    for (const t of ['', ' ', '\n', ' \t \n ']) expect(canSendQuickText(t)).toBe(false);
    expect(canSendQuickText(' hi ')).toBe(true);
  });
});

describe('parseQuickTaskText: first line is the title, the rest is the description', () => {
  it('one line is a title with no description', () => {
    expect(parseQuickTaskText('  Ship the release  ')).toEqual({ ok: true, title: 'Ship the release', description: '' });
  });

  it('splits at the first line break and keeps every later line', () => {
    expect(parseQuickTaskText('Ship it\nTag v1\nNotify QA')).toEqual({ ok: true, title: 'Ship it', description: 'Tag v1\nNotify QA' });
    expect(parseQuickTaskText('Ship it\r\n\r\nDetails here\r\n')).toEqual({ ok: true, title: 'Ship it', description: 'Details here' });
  });

  it('refuses an empty box, with a reason that can be shown', () => {
    expect(parseQuickTaskText('  \n ')).toEqual({ ok: false, reason: 'empty' });
    expect(quickTaskTextProblem('empty')).toBe('Enter a task title first.');
  });

  it('refuses a title over the limit instead of cutting it, and says how to fix it', () => {
    const long = 'x'.repeat(QUICK_TASK_TITLE_MAX + 1);
    expect(parseQuickTaskText(long)).toEqual({ ok: false, reason: 'title-too-long' });
    expect(parseQuickTaskText('x'.repeat(QUICK_TASK_TITLE_MAX))).toMatchObject({ ok: true });
    // a long DESCRIPTION is fine: only the first line is the title
    expect(parseQuickTaskText(`Short\n${long}`)).toMatchObject({ ok: true, title: 'Short' });
    expect(quickTaskTextProblem('title-too-long')).toContain('line break');
  });
});
