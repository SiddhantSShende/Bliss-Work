/**
 * Parsing for the refresh-token cookie the desktop shell mirrors to disk.
 *
 * Lives in shared/ (no Electron imports) so it can be unit-tested like the
 * deep-link and external-URL helpers beside it. The main process uses it from
 * a webRequest hook — see main/session-token.ts for why the cookie jar cannot
 * be trusted to hold the current token in a packaged file:// build.
 */

const COOKIE_NAME = "refresh_token";

/**
 * What one Set-Cookie line says about the refresh token:
 *   a token   → the value, to mirror
 *   ""        → the logout cookie (Max-Age=0 / Expires in the past); clear it
 *   null      → this line is about some other cookie; ignore it
 *
 * Returning "" and null as distinct answers matters: treating a clearing cookie
 * as "no information" would leave a signed-out machine holding a live token.
 */
export function parseRefreshCookie(line: string): string | null {
  // Anchor on a boundary so `xrefresh_token=` or `my_refresh_token=` can't
  // masquerade as ours.
  const m = new RegExp(`(?:^|;\\s*)${COOKIE_NAME}=([^;]*)`, "i").exec(line);
  if (!m) return null;
  const raw = m[1] ?? "";
  try {
    return decodeURIComponent(raw);
  } catch {
    // A malformed percent-escape is not a reason to drop the value on the
    // floor; the server round-trips it verbatim either way.
    return raw;
  }
}

/**
 * Whether `value` is plausibly a refresh token rather than something else read
 * as text — chiefly an encrypted blob that failed to decrypt.
 *
 * Tokens are opaque URL-safe strings (auth-svc: `secrets.token_urlsafe(32)`,
 * 43 characters). The mirror file holds ciphertext whenever the OS offers a
 * secret store, and its plaintext fallback exists for files written where it
 * didn't. Reading ciphertext back as UTF-8 (the keyring locked, the OS profile
 * changed) yields control characters and U+FFFD — and sending that to
 * /auth/refresh gets `code: "unknown"`, which the client treats as the end of
 * the session. A value that cannot be a token must read as "no mirror", so the
 * cookie-jar fallback still gets its turn.
 *
 * Deliberately a shape check and not a length match, so a token format change
 * server-side does not strand every desktop.
 */
export function looksLikeRefreshToken(value: string): boolean {
  return /^[A-Za-z0-9._~+/=-]{16,512}$/.test(value);
}

/**
 * The on-disk mirror binds a token to the origin that issued it.
 *
 * Why: refresh tokens are only meaningful to the backend (database) that minted
 * them. The desktop's API origin has changed between builds — `PROD_ORIGIN` was
 * communication.rnrtechs.com in ac10fa2f (2026-11-25 04:27) and
 * app.blissworknetwork.com again from 14801cce (10:12) — and the mirror file
 * survives upgrades. A token minted by one deployment and presented to the other
 * is answered `code: "unknown"` (terminal: the client ends the session), and it
 * also hands one deployment's credential to a different host. Stamping the
 * origin lets a mirror written for another origin read as "no mirror", so the
 * origin-scoped cookie jar gets its turn instead.
 */
interface MirrorEnvelope {
  v: 1;
  origin: string;
  token: string;
}

export function encodeMirror(origin: string, token: string): string {
  const envelope: MirrorEnvelope = { v: 1, origin, token };
  return JSON.stringify(envelope);
}

/**
 * The token a mirror's text holds for `origin`, or null when it holds none that
 * can be used there: wrong origin, unreadable, or not shaped like a token.
 *
 * A bare token (the pre-envelope format) carries no origin, so it cannot be
 * attributed; it is still honoured, exactly as before, and is rewritten as an
 * envelope the next time any auth response mints a token.
 */
export function decodeMirror(text: string, origin: string): string | null {
  const body = text.trim();
  if (body.startsWith("{")) {
    try {
      const parsed = JSON.parse(body) as Partial<MirrorEnvelope>;
      if (parsed.v !== 1 || parsed.origin !== origin) return null;
      return typeof parsed.token === "string" && looksLikeRefreshToken(parsed.token) ? parsed.token : null;
    } catch {
      return null;
    }
  }
  return looksLikeRefreshToken(body) ? body : null;
}

/**
 * The token state implied by a whole Set-Cookie header (several lines).
 *
 * `undefined` = the header said nothing about the refresh token, so leave what
 * is on disk alone. `null` = clear it. A string = store it. The LAST line that
 * mentions the cookie wins, matching how a browser applies them in order.
 */
export function refreshTokenFromSetCookie(
  lines: readonly string[] | undefined,
): string | null | undefined {
  if (!lines) return undefined;
  let result: string | null | undefined;
  for (const line of lines) {
    const value = parseRefreshCookie(line);
    if (value === null) continue;
    result = value === "" ? null : value;
  }
  return result;
}
