/** How long main gets to answer a token request, and how many times it is asked. */
const TOKEN_REQUEST_TIMEOUT_MS = 10_000;
const TOKEN_REQUEST_ATTEMPTS = 3;

export interface TokenBridge {
  /**
   * Ask main (→ the hidden main renderer, the session's only refresher) for a
   * fresh access token. That renderer can be gone or still loading, so an
   * unanswered request is re-sent a few times and then resolves "" — which every
   * caller already treats as "no token" — instead of hanging the socket's
   * reconnect (or a task action's 401 retry) forever.
   */
  request(): Promise<string>;
  /** Settle every pending request() with the token (or "") main just sent. */
  resolveAll(token: string): void;
}

/** `send` posts a message to main — injected so this stays independent of the
 *  parentPort wiring in ws-process.ts. */
export function createTokenBridge(send: (msg: unknown) => void): TokenBridge {
  const pendingToken: ((t: string) => void)[] = [];

  function request(): Promise<string> {
    return new Promise<string>((resolve) => {
      let attempts = 0;
      const ask = () => {
        const settle = (t: string) => {
          clearTimeout(timer);
          resolve(t);
        };
        const timer = setTimeout(() => {
          pendingToken.splice(pendingToken.indexOf(settle), 1);
          if (++attempts < TOKEN_REQUEST_ATTEMPTS) ask();
          else resolve("");
        }, TOKEN_REQUEST_TIMEOUT_MS);
        pendingToken.push(settle);
        send({ type: "need-token" });
      };
      ask();
    });
  }

  function resolveAll(token: string): void {
    while (pendingToken.length) pendingToken.shift()!(token);
  }

  return { request, resolveAll };
}
