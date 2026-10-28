import { channelResultSubtitle, memberCountText } from '../quickRows';

describe('memberCountText', () => {
  it('counts members, with the singular for one', () => {
    expect(memberCountText(12)).toBe('12 members');
    expect(memberCountText(1)).toBe('1 member');
    expect(memberCountText(0)).toBe('0 members');
  });
  it('says nothing when there is no usable count — never an invented number', () => {
    expect(memberCountText(undefined)).toBeNull();
    expect(memberCountText(null)).toBeNull();
    expect(memberCountText(Number.NaN)).toBeNull();
    expect(memberCountText(-3)).toBeNull();
  });
});

describe('channelResultSubtitle', () => {
  it('reads "Channel • N members" from the real count', () => {
    expect(channelResultSubtitle({ memberCount: 8 })).toBe('Channel • 8 members');
    expect(channelResultSubtitle({ memberCount: 1 })).toBe('Channel • 1 member');
  });
  it('drops the count rather than faking one', () => {
    expect(channelResultSubtitle({ memberCount: undefined as unknown as number })).toBe('Channel');
  });
});
