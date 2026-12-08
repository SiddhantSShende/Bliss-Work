/**
 * The client's registry of remotely-controllable capabilities.
 *
 * MIRRORS services/auth-svc/app/feature_control/catalogue.py. A test (catalogue.test.ts) reads that file and fails if
 * the two lists differ, so an id cannot be added on one side only. An id the server sends that is NOT listed here is
 * ignored (a newer server talking to this older client); an id listed here that the server omits takes `fallback`.
 *
 * `fallback` is "what this build does with no configuration at all". Every v1 id exists today and is enabled, so the
 * fallback is `true`: a fresh install that is offline, or one whose cache has expired, behaves exactly like the
 * pre-OTA app. A capability that should only run once the server has confirmed it sets `failClosed` (default OFF
 * when there is no valid configuration, whatever `fallback` says).
 */

export const FEATURE_IDS = [
  "module.analytics",
  "module.mail",
  "module.meetings",
  "module.chats",
  "module.tasks",
  "module.channels",
  "module.members",
  "feature.mail.external",
  "feature.tasks.export",
  "feature.members.activity",
] as const;

export type FeatureId = (typeof FEATURE_IDS)[number];

export interface FeatureDef {
  readonly kind: "module" | "feature";
  readonly fallback: boolean;
  readonly failClosed: boolean;
  readonly parent?: FeatureId;
}

export const FEATURES: Readonly<Record<FeatureId, FeatureDef>> = {
  "module.analytics": { kind: "module", fallback: true, failClosed: false },
  "module.mail": { kind: "module", fallback: true, failClosed: false },
  "module.meetings": { kind: "module", fallback: true, failClosed: false },
  "module.chats": { kind: "module", fallback: true, failClosed: false },
  "module.tasks": { kind: "module", fallback: true, failClosed: false },
  "module.channels": { kind: "module", fallback: true, failClosed: false },
  "module.members": { kind: "module", fallback: true, failClosed: false },
  // DEFERRED FEATURE — BLISSWORK EXTERNAL MAIL V2: fallback is OFF on purpose (mirrors default=False in the server
  // catalogue). Do NOT delete this entry or the components it gates; see docs/architecture/DEFERRED_EXTERNAL_MAIL_V2.md.
  "feature.mail.external": { kind: "feature", fallback: false, failClosed: false, parent: "module.mail" },
  "feature.tasks.export": { kind: "feature", fallback: true, failClosed: false, parent: "module.tasks" },
  "feature.members.activity": { kind: "feature", fallback: true, failClosed: false, parent: "module.members" },
};

export function isFeatureId(value: string): value is FeatureId {
  return Object.prototype.hasOwnProperty.call(FEATURES, value);
}

/** Dashboard widgets on /app/analytics, in default order. Mirrors DASHBOARD_WIDGETS on the server. */
export const WIDGET_IDS = [
  "kpis",
  "projectPerformance",
  "personWorkload",
  "workloadVsCompletion",
  "statusDistribution",
  "statusFlow",
  "activityPulse",
] as const;

export type WidgetId = (typeof WIDGET_IDS)[number];

export function isWidgetId(value: string): value is WidgetId {
  return (WIDGET_IDS as readonly string[]).includes(value);
}

/** Rail section key -> the module id that gates it. `org` and `settings` are deliberately absent: they are never
 *  remotely hideable (sign-out, MFA, organisation and billing management live there). */
export const NAV_MODULE: Readonly<Record<string, FeatureId>> = {
  analytics: "module.analytics",
  mail: "module.mail",
  meetings: "module.meetings",
  chats: "module.chats",
  tasks: "module.tasks",
  channels: "module.channels",
  members: "module.members",
};

/** Order the app lands on when `/app` is opened and the first choice is switched off. */
export const LANDING_ORDER: readonly FeatureId[] = [
  "module.analytics",
  "module.mail",
  "module.chats",
  "module.tasks",
  "module.meetings",
  "module.channels",
  "module.members",
];

export const LANDING_PATH: Readonly<Record<string, string>> = {
  "module.analytics": "/app/analytics",
  "module.mail": "/app/mail",
  "module.chats": "/app/chats",
  "module.tasks": "/app/tasks/allocated",
  "module.meetings": "/app/meetings",
  "module.channels": "/app/channels",
  "module.members": "/app/members",
};
