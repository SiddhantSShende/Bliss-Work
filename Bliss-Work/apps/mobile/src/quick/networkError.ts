/** Transport-level failures (no route, DNS, refused, timeout) as opposed to an HTTP answer from the server. */
const NETWORK_FAILURE = /fetch failed|network request failed|failed to fetch|failed to connect|connectexception|unknownhost|unable to resolve|network error|socket|unreachable|timed? ?out|aborted|offline|ENOTFOUND/i;

export const NO_INTERNET_MESSAGE = 'No internet connection. Check your connection and try again.';

export function isNetworkFailure(message: string): boolean {
  return NETWORK_FAILURE.test(message);
}
