import {
  MAX_FORWARD_MESSAGES,
  deleteOptions,
  inConversationOrder,
  isSelectable,
  pruneSelection,
  selectionLabel,
  toggleId,
  type SelectableMessage,
} from '../messageSelection';

const msg = (id: string, senderId: string, over: Partial<SelectableMessage> = {}): SelectableMessage => ({ id, senderId, ...over });

describe('selectionLabel (derived from the real count)', () => {
  it.each([
    [1, '1 message selected'],
    [2, '2 messages selected'],
    [5, '5 messages selected'],
    [0, '0 messages selected'],
  ])('%i -> %s', (n, label) => expect(selectionLabel(n)).toBe(label));
});

describe('toggleId', () => {
  it('adds, removes, and never duplicates', () => {
    let ids: string[] = [];
    ids = toggleId(ids, 'a');
    ids = toggleId(ids, 'b');
    ids = toggleId(ids, 'c');
    expect(ids).toEqual(['a', 'b', 'c']);
    expect(selectionLabel(ids.length)).toBe('3 messages selected');
    ids = toggleId(ids, 'b');
    expect(ids).toEqual(['a', 'c']);
    expect(toggleId(toggleId(['a'], 'a'), 'a')).toEqual(['a']);
  });
});

describe('isSelectable', () => {
  it('an unsent message can never be ticked', () => {
    for (const p of ['select', 'forward', 'delete'] as const) expect(isSelectable(msg('temp:9', 'u'), p)).toBe(false);
  });
  it('a deleted-message tombstone cannot be forwarded, but can still be removed from my own view', () => {
    const gone = msg('1', 'u', { deletedForAll: true });
    expect(isSelectable(gone, 'forward')).toBe(false);
    expect(isSelectable(gone, 'select')).toBe(false);
    expect(isSelectable(gone, 'delete')).toBe(true);
  });
  it('system lines can be deleted for me but not forwarded', () => {
    const missed = msg('1', 'u', { kind: 'call_missed' });
    expect(isSelectable(missed, 'delete')).toBe(true);
    expect(isSelectable(missed, 'forward')).toBe(false);
    expect(isSelectable(missed, 'select')).toBe(false);
  });
  it('ordinary and text-kind messages are selectable for everything', () => {
    expect(isSelectable(msg('1', 'u'), 'forward')).toBe(true);
    expect(isSelectable(msg('1', 'u', { kind: 'text' }), 'delete')).toBe(true);
  });
});

describe('inConversationOrder', () => {
  const all = [msg('1', 'a'), msg('2', 'b'), msg('3', 'a'), msg('4', 'b')];
  it('returns the selection oldest-first regardless of tick order, without duplicates', () => {
    expect(inConversationOrder(['4', '2', '2', '3'], all).map((m) => m.id)).toEqual(['2', '3', '4']);
  });
  it('ignores ids that are not in the conversation', () => {
    expect(inConversationOrder(['9', '1'], all).map((m) => m.id)).toEqual(['1']);
  });
});

describe('pruneSelection', () => {
  it('drops ids that disappeared or became unselectable', () => {
    const now = [msg('1', 'a'), msg('2', 'a', { deletedForAll: true })];
    expect(pruneSelection(['1', '2', '3'], now, 'forward')).toEqual(['1']);
    expect(pruneSelection(['1', '2', '3'], now, 'delete')).toEqual(['1', '2']);
  });
});

describe('deleteOptions — what the delete dialog may offer', () => {
  const me = 'me';
  it('all mine: Delete for me AND Delete for everyone', () => {
    expect(deleteOptions([msg('1', me), msg('2', me)], me)).toEqual({ ownership: 'own', forMe: true, forEveryone: true });
  });
  it("all someone else's: only Delete for me", () => {
    expect(deleteOptions([msg('1', 'x'), msg('2', 'y')], me)).toEqual({ ownership: 'others', forMe: true, forEveryone: false });
  });
  it('mixed ownership: never Delete for everyone', () => {
    const o = deleteOptions([msg('1', me), msg('2', 'x')], me);
    expect(o).toEqual({ ownership: 'mixed', forMe: true, forEveryone: false });
  });
  it('a single message of mine, a single message of theirs', () => {
    expect(deleteOptions([msg('1', me)], me).forEveryone).toBe(true);
    expect(deleteOptions([msg('1', 'x')], me).forEveryone).toBe(false);
  });
  it('an empty selection, or an unknown caller, never offers it', () => {
    expect(deleteOptions([], me).forEveryone).toBe(false);
    expect(deleteOptions([msg('1', me)], undefined).forEveryone).toBe(false);
  });
});

it('the forward cap matches the server (50 messages per batch)', () => {
  expect(MAX_FORWARD_MESSAGES).toBe(50);
});
