import { labelFor, labelWithYou, makeNameOf, membersFor, YOU } from '../you';

const users = [{ id: 'a', displayName: 'Piyush' }, { id: 'me', displayName: 'Mayank' }, { id: 'c', displayName: 'Luv' }];

describe('labelFor', () => {
  it('shows "You" for the signed-in user and the real name for everyone else', () => {
    expect(labelFor('me', 'Mayank', 'me')).toBe(YOU);
    expect(labelFor('a', 'Piyush', 'me')).toBe('Piyush');
  });
  it('decides by user id, never by name: another person called Mayank is not "You"', () => {
    expect(labelFor('someone-else', 'Mayank', 'me')).toBe('Mayank');
  });
  it('shows real names while nobody is signed in', () => {
    expect(labelFor('me', 'Mayank', null)).toBe('Mayank');
    expect(labelFor('me', 'Mayank', undefined)).toBe('Mayank');
  });
});

describe('makeNameOf', () => {
  const nameOf = makeNameOf('me', new Map([['a', 'Piyush Kumar']]));
  it('is "You" for me, the directory name for others, and the task’s own name when the directory has none', () => {
    expect(nameOf('me', 'mayank')).toBe('You');
    expect(nameOf('a', 'piyush')).toBe('Piyush Kumar');
    expect(nameOf('zzz', 'fallback-name')).toBe('fallback-name');
  });
});

describe('membersFor', () => {
  it('leaves the signed-in user out by default (every other picker)', () => {
    expect(membersFor(users, 'me', false).map((u) => u.id)).toEqual(['a', 'c']);
  });
  it('includes the real current user, first, when a task picker asks for it — keeping the real id and name', () => {
    const list = membersFor(users, 'me', true);
    expect(list.map((u) => u.id)).toEqual(['me', 'a', 'c']);
    expect(list[0]).toEqual({ id: 'me', displayName: 'Mayank' }); // untouched real data
  });
  it('invents nobody: if the directory has no entry for me, nothing is added', () => {
    expect(membersFor(users.filter((u) => u.id !== 'me'), 'me', true).map((u) => u.id)).toEqual(['a', 'c']);
  });
  it('does not mutate the directory', () => {
    const copy = JSON.stringify(users);
    membersFor(users, 'me', true);
    expect(JSON.stringify(users)).toBe(copy);
  });
});

describe('labelWithYou', () => {
  it('tags the signed-in user "(You)" but keeps their real name, by id', () => {
    expect(labelWithYou('me', 'mayank', 'me')).toBe('mayank (You)');
    expect(labelWithYou('a', 'Piyush', 'me')).toBe('Piyush');
  });
  it('never tags a different person who happens to share the name', () => {
    expect(labelWithYou('other', 'mayank', 'me')).toBe('mayank');
  });
  it('tags nobody while nobody is signed in', () => {
    expect(labelWithYou('me', 'mayank', undefined)).toBe('mayank');
  });
});
