import { NO_INTERNET_MESSAGE, isNetworkFailure } from '../networkError';

describe('isNetworkFailure', () => {
  it.each([
    'fetch failed: java.net.ConnectException: Failed to connect to /10.0.2.2:8004',
    'Network request failed',
    'The request timed out',
    'Failed to fetch',
  ])('reads a transport failure as "no internet": %s', (msg) => {
    expect(isNetworkFailure(msg)).toBe(true);
  });

  it('does not mistake a server answer for a network failure', () => {
    expect(isNetworkFailure('{"error":"channel is read only"}')).toBe(false);
    expect(isNetworkFailure('You are not a member of this channel')).toBe(false);
  });

  it('has a plain user-facing message', () => {
    expect(NO_INTERNET_MESSAGE).toMatch(/internet/i);
  });
});
