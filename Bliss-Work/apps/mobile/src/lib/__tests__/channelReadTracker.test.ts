import { createReadTracker, isRealSeq, type ReadTrackerDeps } from '../channelReadTracker';

/** Deterministic timers + a controllable server. */
function setup(opts: { debounceMs?: number; retryMs?: number } = {}) {
  let now = 0;
  let nextId = 1;
  const timers = new Map<number, { at: number; fn: () => void }>();
  const sends: number[] = [];
  const pending: { seq: number; ok: () => void; fail: (e?: unknown) => void }[] = [];
  const acked: number[] = [];
  const deps: ReadTrackerDeps = {
    send: (seq) => {
      sends.push(seq);
      return new Promise((resolve, reject) => pending.push({ seq, ok: () => resolve(undefined), fail: (e) => reject(e ?? new Error('offline')) }));
    },
    setTimer: (fn, ms) => {
      const id = nextId++;
      timers.set(id, { at: now + ms, fn });
      return id;
    },
    clearTimer: (h) => void timers.delete(h as number),
    onAcked: (s) => acked.push(s),
  };
  const tracker = createReadTracker(deps, { debounceMs: 600, retryMs: 15_000, ...opts });
  const advance = async (ms: number) => {
    now += ms;
    for (const [id, t] of [...timers]) {
      if (t.at <= now) {
        timers.delete(id);
        t.fn();
      }
    }
    await Promise.resolve();
    await Promise.resolve();
  };
  const settle = async (i: number, ok = true) => {
    if (ok) pending[i]!.ok();
    else pending[i]!.fail();
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
  };
  return { tracker, sends, pending, acked, advance, settle, timers: () => timers.size };
}

describe('isRealSeq', () => {
  it('accepts server positions and rejects placeholders and junk', () => {
    expect(isRealSeq(1)).toBe(true);
    expect(isRealSeq(48213)).toBe(true);
    expect(isRealSeq(Number.MAX_SAFE_INTEGER)).toBe(false); // an unsent message's placeholder seq
    for (const bad of [0, -3, 1.5, Number.NaN, Number.POSITIVE_INFINITY, '7', null, undefined]) expect(isRealSeq(bad)).toBe(false);
  });
});

describe('what counts as read', () => {
  it('reports nothing until the channel is actually being looked at', async () => {
    const h = setup();
    h.tracker.visible([4, 5, 6]);
    await h.advance(5000);
    expect(h.sends).toEqual([]);
    expect(h.timers()).toBe(0);
  });

  it('reports the HIGHEST message on screen, once the dwell has passed — not on first sight', async () => {
    const h = setup();
    h.tracker.setActive(true);
    h.tracker.visible([4, 6, 5]);
    await h.advance(300);
    expect(h.sends).toEqual([]);
    await h.advance(400);
    expect(h.sends).toEqual([6]);
  });

  it('never counts an unsent message: its placeholder seq would mark the whole future channel read', async () => {
    const h = setup();
    h.tracker.setActive(true);
    h.tracker.visible([7, Number.MAX_SAFE_INTEGER]);
    await h.advance(700);
    expect(h.sends).toEqual([7]);
    h.tracker.visible([Number.MAX_SAFE_INTEGER]); // only an unsent one visible
    await h.advance(2000);
    expect(h.sends).toEqual([7]);
  });

  it('a screen with nothing visible reports nothing', async () => {
    const h = setup();
    h.tracker.setActive(true);
    h.tracker.visible([]);
    await h.advance(2000);
    expect(h.sends).toEqual([]);
  });
});

describe('not while they are away', () => {
  it('backgrounding cancels a pending report, and nothing is sent while away', async () => {
    const h = setup();
    h.tracker.setActive(true);
    h.tracker.visible([9]);
    await h.advance(300);
    h.tracker.setActive(false);
    expect(h.timers()).toBe(0);
    await h.advance(5000);
    expect(h.sends).toEqual([]);
  });

  it('what is on screen when they come back is what gets reported (visibility was tracked meanwhile)', async () => {
    const h = setup();
    h.tracker.setActive(true);
    h.tracker.setActive(false);
    h.tracker.visible([12, 13]); // the list re-reports while the app is hidden: not a read
    await h.advance(5000);
    expect(h.sends).toEqual([]);
    h.tracker.setActive(true);
    await h.advance(700);
    expect(h.sends).toEqual([13]);
  });

  it('a notification arriving changes nothing: with nothing visible and the app away, no request exists', async () => {
    const h = setup();
    await h.advance(60_000);
    expect(h.sends).toEqual([]);
  });
});

describe('no duplicate or excess requests', () => {
  it('a burst of scrolling is one request, for where they stopped', async () => {
    const h = setup();
    h.tracker.setActive(true);
    for (const seq of [10, 11, 12, 13, 14, 15]) {
      h.tracker.visible([seq]);
      await h.advance(200);
    }
    await h.advance(700);
    expect(h.sends).toEqual([15]);
  });

  it('a very long continuous scroll still reports now and then (max wait), not only when it stops', async () => {
    const h = setup();
    h.tracker.setActive(true);
    for (let i = 1; i <= 60; i++) {
      h.tracker.visible([i]); // a new position every 200ms for 12 seconds
      await h.advance(200);
      if (h.pending.length > h.sends.length - 1 && h.pending.length > 0) await h.settle(h.pending.length - 1);
    }
    expect(h.sends.length).toBeGreaterThanOrEqual(2);
    expect(h.sends.length).toBeLessThanOrEqual(4); // not one per tick
    expect(h.sends).toEqual([...h.sends].sort((a, b) => a - b)); // always forward
  });

  it('re-reporting the same visible set does not keep postponing the send', async () => {
    const h = setup();
    h.tracker.setActive(true);
    h.tracker.visible([8]);
    for (let i = 0; i < 10; i++) {
      await h.advance(100);
      h.tracker.visible([8]);
    }
    expect(h.sends).toEqual([8]);
  });

  it('the same or a lower position is never sent again', async () => {
    const h = setup();
    h.tracker.setActive(true);
    h.tracker.visible([20]);
    await h.advance(700);
    await h.settle(0);
    h.tracker.visible([20]);
    await h.advance(2000);
    h.tracker.visible([5, 6]); // scrolled back to older messages
    await h.advance(2000);
    expect(h.sends).toEqual([20]);
    expect(h.tracker.acked).toBe(20);
  });

  it('only one request is in flight at a time; scrolling on while it is out sends the newer position after', async () => {
    const h = setup();
    h.tracker.setActive(true);
    h.tracker.visible([30]);
    await h.advance(700);
    h.tracker.visible([35]);
    await h.advance(2000);
    expect(h.sends).toEqual([30]); // still waiting on the first answer
    await h.settle(0);
    await h.advance(700);
    expect(h.sends).toEqual([30, 35]);
  });

  it('moving forward reports each new high-water mark once', async () => {
    const h = setup();
    h.tracker.setActive(true);
    h.tracker.visible([1]);
    await h.advance(700);
    await h.settle(0);
    h.tracker.visible([2]);
    await h.advance(700);
    await h.settle(1);
    h.tracker.visible([2]);
    await h.advance(5000);
    expect(h.sends).toEqual([1, 2]);
    expect(h.acked).toEqual([1, 2]);
  });
});

describe('offline and reconnect', () => {
  it('a failed send is not counted as read, and is retried later with the same position', async () => {
    const h = setup();
    h.tracker.setActive(true);
    h.tracker.visible([40]);
    await h.advance(700);
    await h.settle(0, false); // offline
    expect(h.tracker.acked).toBe(0);
    expect(h.acked).toEqual([]);
    await h.advance(14_000);
    expect(h.sends).toEqual([40]);
    await h.advance(2000);
    expect(h.sends).toEqual([40, 40]); // the retry
    await h.settle(1);
    expect(h.tracker.acked).toBe(40);
    await h.advance(60_000);
    expect(h.sends).toEqual([40, 40]); // and then it stops
  });

  it('keeps retrying through a long outage, one request per interval, never in parallel', async () => {
    const h = setup();
    h.tracker.setActive(true);
    h.tracker.visible([50]);
    await h.advance(700);
    for (let i = 0; i < 3; i++) {
      await h.settle(i, false);
      await h.advance(15_000);
    }
    expect(h.sends).toEqual([50, 50, 50, 50]);
    expect(h.pending.filter((_, i) => i < 4).length).toBe(4);
  });

  it('while offline AND away, nothing is retried', async () => {
    const h = setup();
    h.tracker.setActive(true);
    h.tracker.visible([60]);
    await h.advance(700);
    await h.settle(0, false);
    h.tracker.setActive(false);
    await h.advance(120_000);
    expect(h.sends).toEqual([60]);
    h.tracker.setActive(true);
    await h.advance(700);
    expect(h.sends).toEqual([60, 60]);
  });
});

describe('leaving the screen', () => {
  it('dispose stops everything, including a late answer', async () => {
    const h = setup();
    h.tracker.setActive(true);
    h.tracker.visible([70]);
    await h.advance(700);
    h.tracker.dispose();
    await h.settle(0, false);
    await h.advance(60_000);
    expect(h.sends).toEqual([70]);
    h.tracker.visible([80]);
    h.tracker.setActive(true);
    await h.advance(5000);
    expect(h.sends).toEqual([70]);
  });
});
