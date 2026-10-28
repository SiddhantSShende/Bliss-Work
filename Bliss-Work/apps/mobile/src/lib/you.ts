/**
 * "You" for the signed-in user — a DISPLAY rule only. Whether a member is the current user
 * is decided by comparing user ids (never names), and nothing stored or sent changes: the
 * backend, the profile name and every request payload keep using the real name and id. Anyone
 * else looking at the same member sees the real name.
 */
export const YOU = 'You';

/** What to print for a person: "You" when `userId` is the signed-in user, else their real name. */
export function labelFor(userId: string, name: string, meId: string | null | undefined): string {
  return meId != null && userId === meId ? YOU : name;
}

/** The New Task picker's wording: "mayank (You)" for the signed-in user — their real name kept, tagged — else the name. Same id rule as `labelFor`. */
export function labelWithYou(userId: string, name: string, meId: string | null | undefined): string {
  return meId != null && userId === meId ? `${name} (${YOU})` : name;
}

/** A `nameOf` for task rows: "You" for me, otherwise the directory's real name, else the fallback the task carries. */
export function makeNameOf(meId: string | null | undefined, nameById: ReadonlyMap<string, string>) {
  return (userId: string, fallback: string): string => (meId != null && userId === meId ? YOU : nameById.get(userId) ?? fallback);
}

/**
 * The people a picker offers. Most pickers exclude the signed-in user (you do not chat with or
 * invite yourself), but assigning a task to yourself is legitimate, so a task picker asks to
 * include them — as the REAL directory entry (real id), listed first.
 */
export function membersFor<T extends { id: string }>(directory: readonly T[], meId: string | null | undefined, includeMe: boolean): T[] {
  if (includeMe) {
    const me = meId != null ? directory.find((u) => u.id === meId) : undefined;
    return me ? [me, ...directory.filter((u) => u.id !== meId)] : [...directory];
  }
  return directory.filter((u) => u.id !== meId);
}
