/**
 * The signed-in user id, read from the access token's `sub` claim.
 *
 * NOT authentication and never used as such: the signature is not checked and
 * the claims are not trusted for anything. The only question being asked is
 * "did I send this message myself", and the worst case of a wrong answer is a
 * missing or a duplicated popup. Every real authorization decision is made
 * server-side against a verified token.
 */
export function userIdFromToken(token: string | null): string | null {
  if (!token) return null;
  const [, claims] = token.split(".");
  if (!claims) return null;
  try {
    const json = Buffer.from(claims, "base64url").toString("utf8");
    const sub = (JSON.parse(json) as { sub?: unknown }).sub;
    return typeof sub === "string" && sub ? sub : null;
  } catch {
    // A token we cannot read is a token we do not use. Popups degrade; nothing
    // else depends on this.
    return null;
  }
}
