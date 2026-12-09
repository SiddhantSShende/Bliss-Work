import { isDecidedNoSession, sessionBootstrapRetryDelay, shouldRetrySessionBootstrap } from '../sessionBootstrapPolicy';

describe('session bootstrap retry policy', () => {
  it('retries a transient null refresh result instead of treating it as logout', () => {
    expect(shouldRetrySessionBootstrap(null, false)).toBe(true);
  });

  it('stops retrying after a terminal refresh failure', () => {
    expect(shouldRetrySessionBootstrap(null, true)).toBe(false);
  });

  it('stops retrying when refresh succeeds', () => {
    expect(shouldRetrySessionBootstrap({ accessToken: 'token' }, false)).toBe(false);
  });

  it('backs off retries and caps the delay', () => {
    expect([1, 2, 3, 20].map(sessionBootstrapRetryDelay)).toEqual([1_000, 2_000, 4_000, 30_000]);
  });
});

describe('decided "no session" (FE-01: fresh install / signed-out relaunch must reach login)', () => {
  it('treats a server rejection with no session as decided, so the store leaves "loading"', () => {
    expect(isDecidedNoSession(null, 'rejected')).toBe(true);
    expect(isDecidedNoSession(null, 'terminal')).toBe(true);
  });

  it('keeps waiting when the answer is unknown (offline, 5xx, 503, superseded)', () => {
    for (const outcome of ['offline', 'ambiguous', 'unavailable', 'superseded']) {
      expect(isDecidedNoSession(null, outcome)).toBe(false);
    }
  });

  it('is never "no session" when a session came back', () => {
    expect(isDecidedNoSession({ accessToken: 't' }, 'ok')).toBe(false);
  });
});
