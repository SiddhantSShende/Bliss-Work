/**
 * Mobile-only user-facing text for remote configuration and updates. English only, like the rest of the app
 * (src/i18n AVAILABLE_LOCALES = ['en']). Operator-written text (notice, update message) comes from the server.
 */
export const OTA_STRINGS = {
  unavailableTitle: 'This section is temporarily unavailable',
  unavailableHint: 'It has been switched off for now. Everything else keeps working.',
  unavailableBack: 'Back to home',
  requiredTitle: 'Update BlissWork to continue',
  requiredBody: 'This version of BlissWork is no longer supported and needs to be updated from the app store before you can keep using it.',
  requiredAndroid: 'Open Google Play, find BlissWork and tap Update.',
  requiredIos: 'Open the App Store, find BlissWork and tap Update.',
  versionLine: (v: string) => `You are using version ${v}.`,
  openStore: 'Open the store page',
  checkAgain: "I've updated, check again",
  checking: 'Checking…',
  stillRequired: 'This version is still not supported.',
  signOut: 'Sign out',
  noticeLabel: 'Announcement',
  updateAvailable: 'A newer version of BlissWork is available in the app store.',
  dismiss: 'Dismiss',
  otaReadyTitle: 'An update is ready',
  otaReadyRollback: 'A fix is ready to install',
  otaReadyHint: 'Restart BlissWork to use it. It also installs the next time you open the app.',
  otaRestart: 'Restart now',
  otaLater: 'Later',
  otaBusy: 'Finish your call, meeting or upload first — the update installs the next time you open the app.',
} as const;
