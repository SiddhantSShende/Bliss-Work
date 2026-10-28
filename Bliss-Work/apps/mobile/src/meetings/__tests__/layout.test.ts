import type { RoomParticipantView } from '../../calls/roomController';
import { formatElapsed, gridColumns, participantCountLabel, pickStage, tileSize, updateLastSpoke } from '../layout';

const P = (id: string, o: Partial<RoomParticipantView> = {}): RoomParticipantView => ({ identity: id, name: id, isLocal: id === 'me', speaking: false, micOn: true, camOn: false, ...o });

describe('pickStage', () => {
  it('alone: you on the stage, nothing else', () => {
    const p = pickStage([P('me')]);
    expect(p.mode).toBe('alone');
    expect(p.stage?.identity).toBe('me');
    expect(p.others).toEqual([]);
  });

  it('two people: the other person on stage, you as the corner preview', () => {
    const p = pickStage([P('me'), P('bob')]);
    expect(p.mode).toBe('pair');
    expect(p.stage?.identity).toBe('bob');
    expect(p.others.map((x) => x.identity)).toEqual(['me']);
  });

  it('many people: the person speaking now takes the stage, you are last', () => {
    const p = pickStage([P('me'), P('a'), P('b', { speaking: true }), P('c')]);
    expect(p.mode).toBe('speaker');
    expect(p.stage?.identity).toBe('b');
    expect(p.others.map((x) => x.identity)).toEqual(['a', 'c', 'me']);
  });

  it('nobody speaking: the most recent speaker stays, else the first remote', () => {
    const list = [P('me'), P('a'), P('b'), P('c')];
    expect(pickStage(list, { lastSpokeAt: { a: 10, c: 50, b: 20 } }).stage?.identity).toBe('c');
    expect(pickStage(list).stage?.identity).toBe('a');
  });

  it('a shared screen outranks everything and keeps the sharer as a thumbnail', () => {
    const list = [P('me'), P('a', { speaking: true }), P('b', { sharing: true, screenRef: {} })];
    const p = pickStage(list, { pinned: 'a' });
    expect(p.mode).toBe('share');
    expect(p.stageIsScreen).toBe(true);
    expect(p.stage?.identity).toBe('b');
    expect(p.others.map((x) => x.identity)).toEqual(['b', 'a', 'me']);
  });

  describe('a remote participant sharing their screen (laptop → phone)', () => {
    const cam = { camOn: true, videoRef: { cam: true } };
    const screen = { sharing: true, screenRef: { screen: true } };

    it('camera + screen: the SCREEN is the large stage, and the camera stays reachable as a thumbnail', () => {
      const laptop = P('laptop', { ...cam, ...screen });
      const p = pickStage([P('me'), laptop]);
      expect(p.mode).toBe('share');
      expect(p.stageIsScreen).toBe(true);
      expect(p.stage).toBe(laptop);
      // The tile draws the screen track when stageIsScreen, never the camera one.
      expect(p.stage?.screenRef).toEqual({ screen: true });
      expect(p.others[0]).toBe(laptop);
      expect(p.others[0]?.videoRef).toEqual({ cam: true });
    });

    it('screen only (camera off): still staged — a share needs no camera', () => {
      const laptop = P('laptop', { camOn: false, ...screen });
      const p = pickStage([P('me'), laptop]);
      expect(p.stageIsScreen).toBe(true);
      expect(p.stage).toBe(laptop);
    });

    it('a share that has not delivered a track yet is NOT staged (no black stage / endless loading)', () => {
      const p = pickStage([P('me'), P('laptop', { sharing: true, screenRef: undefined })]);
      expect(p.stageIsScreen).toBe(false);
      expect(p.mode).toBe('pair');
    });

    it('when the share stops the call returns to the normal layout, and a second share is staged again', () => {
      const during = pickStage([P('me'), P('laptop', { ...cam, ...screen })]);
      expect(during.stageIsScreen).toBe(true);
      const after = pickStage([P('me'), P('laptop', { ...cam, sharing: false, screenRef: undefined })]);
      expect(after.stageIsScreen).toBe(false);
      expect(after.mode).toBe('pair');
      const again = pickStage([P('me'), P('laptop', { ...cam, ...screen })]);
      expect(again.stageIsScreen).toBe(true);
    });

    it('with several remote sharers the first one is staged; the others remain thumbnails', () => {
      const a = P('a', screen);
      const b = P('b', screen);
      const p = pickStage([P('me'), a, b]);
      expect(p.stage).toBe(a);
      expect(p.others).toContain(b);
    });
  });

  it('our own shared screen is never put on our own stage', () => {
    const p = pickStage([P('me', { sharing: true, screenRef: {} }), P('a'), P('b')]);
    expect(p.mode).toBe('speaker');
    expect(p.stageIsScreen).toBe(false);
  });

  it('a sharing flag without a track is not enough to take the stage', () => {
    expect(pickStage([P('me'), P('a', { sharing: true }), P('b')]).mode).toBe('speaker');
  });

  it('pinned wins over the speaker, but only while that person is still there', () => {
    const list = [P('me'), P('a'), P('b', { speaking: true })];
    expect(pickStage(list, { pinned: 'a' })).toMatchObject({ mode: 'pinned', stage: { identity: 'a' } });
    expect(pickStage(list, { pinned: 'gone' }).mode).toBe('speaker');
  });

  it('nobody in the room yields an empty stage rather than crashing', () => {
    expect(pickStage([]).stage).toBeNull();
  });
});

describe('updateLastSpoke', () => {
  it('records remote speakers, forgets people who left, and keeps identity when unchanged', () => {
    const list = [P('me', { speaking: true }), P('a', { speaking: true }), P('b')];
    const t1 = updateLastSpoke({}, list, 100);
    expect(t1).toEqual({ a: 100 });
    const quiet = [P('me'), P('a'), P('b')];
    expect(updateLastSpoke(t1, quiet, 200)).toBe(t1);
    expect(updateLastSpoke(t1, [P('me'), P('b')], 300)).toEqual({});
  });
});

describe('grid sizing', () => {
  it('uses 1 column for one tile and 2 on phones, 3 on wide screens', () => {
    expect(gridColumns(1, 360, false)).toBe(1);
    expect(gridColumns(4, 360, false)).toBe(2);
    expect(gridColumns(4, 800, false)).toBe(3);
    expect(gridColumns(4, 640, true)).toBe(2);
    expect(gridColumns(4, 900, true)).toBe(3);
  });

  it('fits the tiles inside the width on the smallest phones', () => {
    for (const width of [320, 360, 412, 600]) {
      for (const cols of [1, 2, 3]) {
        const { w } = tileSize(width - 32, cols, 8);
        expect(w * cols + 8 * (cols - 1)).toBeLessThanOrEqual(width - 32);
      }
    }
  });
});

describe('labels', () => {
  it('formats the meeting clock and participant count', () => {
    expect(formatElapsed(0)).toBe('00:00');
    expect(formatElapsed(754_000)).toBe('12:34');
    expect(formatElapsed(3_723_000)).toBe('1:02:03');
    expect(formatElapsed(-5)).toBe('00:00');
    expect(participantCountLabel(1)).toBe('Only you');
    expect(participantCountLabel(8)).toBe('8 participants');
  });
});
