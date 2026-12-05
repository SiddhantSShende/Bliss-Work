/**
 * The browser tab title for a route — one table, not a call in every screen.
 *
 * The web shell is a single HTML document, so before this existed every screen
 * of the product was titled "BlissWork": a tab strip full of identical tabs,
 * a history list that could not tell Settings from Mail, and a screen reader
 * that announced nothing when the route changed (WCAG 2.4.2 Page Titled).
 *
 * ── What a title may contain ────────────────────────────────────────────────
 * ONLY the name of the section, taken from strings the UI already ships. Never
 * an organisation, channel, project, task, meeting or person: a title is
 * written into browser history, session-restore files, bookmarks and the
 * window list of the OS, all of which outlive the session and are readable
 * without it. The route patterns below that carry an id (`/app/channels/:id`,
 * `/app/tasks/projects/:id`, `/app/members/:id`, `/app/mail/message/:id`) are
 * therefore titled by their SECTION, and the id is never read.
 *
 * Titles reuse existing i18n keys deliberately: a new namespace would have to
 * be translated into every locale (scripts/check-locales.mjs enforces parity),
 * and the section names already are.
 *
 * ── What this is not ────────────────────────────────────────────────────────
 * Not an SEO surface. Every route on this origin is noindex (see
 * apps/web/index.html and infra/caddy); the title is for people and assistive
 * technology. Nothing here is rendered for crawlers, and nothing differs
 * between a crawler and a person.
 *
 * Pure, React-free and i18n-free: the component (RouteTitle.tsx) translates.
 */

export interface TitleKey {
  /** i18n namespace, e.g. "shell". */
  readonly ns: string;
  /** Key inside it, e.g. "nav.settings". */
  readonly key: string;
}

const k = (ns: string, key: string): TitleKey => ({ ns, key });

/** Exact paths, outside /app. */
const PUBLIC_TITLES: Readonly<Record<string, TitleKey>> = {
  "/login": k("auth", "login.signIn"),
  "/onboarding": k("auth", "onboarding.title"),
  "/forgot-password": k("auth", "forgotPassword.title"),
  "/reset-password": k("auth", "resetPassword.title"),
  "/verify-email": k("auth", "verifyEmail.confirm.title"),
  "/mfa-challenge": k("auth", "mfaChallenge.challenge.title"),
  "/join": k("meetings", "handoff.title"),
};

/**
 * First path segment after /app → section. Segments not listed (operator/*,
 * anything added later) fall through to null, i.e. the document keeps whatever
 * title it has — "BlissWork" — rather than guessing.
 */
const APP_SECTIONS: Readonly<Record<string, TitleKey>> = {
  analytics: k("shell", "nav.analytics"),
  mail: k("shell", "nav.mail"),
  inbox: k("shell", "nav.mail"),
  meetings: k("shell", "nav.meetings"),
  chats: k("shell", "nav.chats"),
  channels: k("shell", "nav.channels"),
  members: k("shell", "nav.members"),
  tasks: k("shell", "nav.tasks"),
  search: k("shell", "search.title"),
  invite: k("auth", "invitePage.title"),
  profile: k("account", "profile.header.title"),
  org: k("org", "orgPage.header.title"),
};

/** /app/settings/<sub> → title. `settings` alone is the Settings page. */
const SETTINGS_SUBPAGES: Readonly<Record<string, TitleKey>> = {
  activity: k("settings", "activity.title"),
  security: k("account", "mfaSettings.header.title"),
  sessions: k("account", "activeSessions.header.title"),
  billing: k("subscription", "title"),
};

const SETTINGS = k("settings", "header.title");

/** Every key this module can return, for the test that proves each one exists. */
export const ALL_TITLE_KEYS: readonly TitleKey[] = [
  ...Object.values(PUBLIC_TITLES),
  ...Object.values(APP_SECTIONS),
  ...Object.values(SETTINGS_SUBPAGES),
  SETTINGS,
];

/** Own-property lookup: `/app/constructor` must not resolve to Object.prototype. */
function own(table: Readonly<Record<string, TitleKey>>, key: string): TitleKey | null {
  return Object.prototype.hasOwnProperty.call(table, key) ? table[key]! : null;
}

/**
 * The title key for `pathname`, or null when this module has no opinion.
 *
 * null is returned — and the title left alone — for:
 *   • `/call/:id`      CallWindow sets its own tab title (which meeting), and
 *                      restores the previous one on unmount; clobbering it here
 *                      would undo that.
 *   • `/admin/*`       a separate operator surface with its own fixed English
 *                      copy; "BlissWork" is correct for it.
 *   • unknown paths    the router redirects those before anyone sees them.
 *
 * Only the pathname is read. The query string and hash are never consulted, so
 * an invite token or a redirect target cannot reach a title.
 */
export function titleKeyForPath(pathname: string): TitleKey | null {
  const path = pathname.length > 1 ? pathname.replace(/\/+$/, "") : pathname;

  const exact = own(PUBLIC_TITLES, path);
  if (exact) return exact;

  const parts = path.split("/").filter(Boolean);
  if (parts[0] !== "app") return null;

  if (parts[1] === "settings") return (parts[2] && own(SETTINGS_SUBPAGES, parts[2])) || SETTINGS;
  return (parts[1] && own(APP_SECTIONS, parts[1])) || null;
}

/** "Settings · BlissWork" — the same `title · brand` shape CallWindow uses. */
export function composeTitle(page: string, brand = "BlissWork"): string {
  return `${page} · ${brand}`;
}
