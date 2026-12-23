import i18n from 'i18next';
import { initReactI18next } from 'react-i18next';

/**
 * i18n for the mobile bundle — the React Native counterpart of
 * `packages/app/src/i18n/index.ts`.
 *
 * The shared module reads its English catalogs with `import.meta.glob`, a Vite-only
 * build-time macro that Metro (and Jest) cannot run, and the shared libraries mobile
 * already imports (`refresh`, `relativeTime`, `mailView`, `userLabel`, …) all import
 * that module. metro.config.js and jest.config.js therefore redirect the shared module
 * to THIS file, which exposes the same exports and initialises i18next with the same
 * options — only the way the catalogs are loaded differs. The shared package is not
 * modified.
 *
 * Namespaces are listed explicitly because Jest has no `require.context`;
 * `__tests__/i18n.test.ts` fails if a catalog is added to the shared folder without
 * being added here.
 */
export const AVAILABLE_LOCALES = ['en'] as const;
export type Locale = (typeof AVAILABLE_LOCALES)[number];
export const DEFAULT_LOCALE: Locale = 'en';

const enResources: Record<string, object> = {
  a11y: require('../../../../packages/app/src/i18n/locales/en/a11y.json'),
  account: require('../../../../packages/app/src/i18n/locales/en/account.json'),
  accountDeletion: require('../../../../packages/app/src/i18n/locales/en/accountDeletion.json'),
  activityMeasurement: require('../../../../packages/app/src/i18n/locales/en/activityMeasurement.json'),
  appShell: require('../../../../packages/app/src/i18n/locales/en/appShell.json'),
  auth: require('../../../../packages/app/src/i18n/locales/en/auth.json'),
  billing: require('../../../../packages/app/src/i18n/locales/en/billing.json'),
  callRoom: require('../../../../packages/app/src/i18n/locales/en/callRoom.json'),
  calls: require('../../../../packages/app/src/i18n/locales/en/calls.json'),
  chatList: require('../../../../packages/app/src/i18n/locales/en/chatList.json'),
  chatMedia: require('../../../../packages/app/src/i18n/locales/en/chatMedia.json'),
  chatThread: require('../../../../packages/app/src/i18n/locales/en/chatThread.json'),
  common: require('../../../../packages/app/src/i18n/locales/en/common.json'),
  composer: require('../../../../packages/app/src/i18n/locales/en/composer.json'),
  desktop: require('../../../../packages/app/src/i18n/locales/en/desktop.json'),
  extmail: require('../../../../packages/app/src/i18n/locales/en/extmail.json'),
  featureControl: require('../../../../packages/app/src/i18n/locales/en/featureControl.json'),
  legal: require('../../../../packages/app/src/i18n/locales/en/legal.json'),
  mail: require('../../../../packages/app/src/i18n/locales/en/mail.json'),
  meetings: require('../../../../packages/app/src/i18n/locales/en/meetings.json'),
  members: require('../../../../packages/app/src/i18n/locales/en/members.json'),
  org: require('../../../../packages/app/src/i18n/locales/en/org.json'),
  settings: require('../../../../packages/app/src/i18n/locales/en/settings.json'),
  shell: require('../../../../packages/app/src/i18n/locales/en/shell.json'),
  stickies: require('../../../../packages/app/src/i18n/locales/en/stickies.json'),
  subscription: require('../../../../packages/app/src/i18n/locales/en/subscription.json'),
  tasks: require('../../../../packages/app/src/i18n/locales/en/tasks.json'),
};

export const NAMESPACES = Object.keys(enResources);

// `__DEV__` is a React Native global; it does not exist in the plain-Node Jest project.
const isDev = typeof __DEV__ !== 'undefined' && __DEV__;

void i18n.use(initReactI18next).init({
  resources: { en: enResources },
  lng: DEFAULT_LOCALE,
  fallbackLng: DEFAULT_LOCALE,
  defaultNS: 'common',
  ns: NAMESPACES,
  interpolation: { escapeValue: false }, // React already escapes rendered output
  returnNull: false,
  // A key missing from a locale falls back to the English string, never a blank or a raw key.
  saveMissing: isDev,
  missingKeyHandler: isDev ? (langs, ns, key) => console.warn(`[i18n] missing key "${ns}:${key}" for locale(s)`, langs) : undefined,
});

export default i18n;
