const path = require('node:path');

// The monorepo holds two copies of React (this app's and the one react-native
// resolves); component tests must render with the SAME one react-native uses.
// The shared i18n module uses Vite's `import.meta.glob` (not runnable here); tests get mobile's version,
// exactly as Metro does (see metro.config.js).
const i18nShim = path.resolve(__dirname, 'src/i18n/index.ts');

// Shared helper that is not in packages/app's `exports` (metro.config.js / tsconfig map it too).
const taskDates = path.resolve(__dirname, '../../packages/app/src/lib/taskDates.ts');

const errorText = path.resolve(__dirname, '../../packages/app/src/lib/errorText.ts');
const taskDeadline = path.resolve(__dirname, '../../packages/app/src/lib/taskDeadline.ts');

// Remote-configuration core (React-free modules of packages/app/src/lib/featureControl).
const featureControl = path.resolve(__dirname, '../../packages/app/src/lib/featureControl');
const featureControlMap = { '^@taskboard/app/lib/featureControl/(\\w+)$': `${featureControl}/$1.ts` };

const rnReact = path.dirname(require.resolve('react/package.json', { paths: [require.resolve('react-native/package.json')] }));

// React Navigation and its native companions ship as ES modules, and react-native-svg's CSS helper pulls in
// the ESM-only css-select@7 tree: transpile them to CJS for Jest like react-native itself.
const esmTransformIgnorePattern = 'node_modules/(?!((jest-)?react-native|@react-native(-community)?|@react-navigation|react-native-screens|react-native-safe-area-context|css-select|css-what|domutils|domhandler|dom-serializer|domelementtype|boolbase|nth-check|entities)/)';

module.exports = {
  projects: [
    {
      // The existing pure-logic tests: plain node, as before.
      displayName: 'logic',
      testPathIgnorePatterns: ['/node_modules/', '\\.test\\.tsx$'],
      transformIgnorePatterns: [esmTransformIgnorePattern],
      moduleNameMapper: { '^(\\.\\./)+i18n$': i18nShim, '^@taskboard/app/lib/taskDates$': taskDates, '^@taskboard/app/lib/taskDeadline$': taskDeadline, ...featureControlMap },
    },
    {
      // Component tests (*.test.tsx) render real React Native components.
      displayName: 'components',
      preset: '@react-native/jest-preset',
      testMatch: ['**/*.test.tsx'],
      transformIgnorePatterns: [esmTransformIgnorePattern],
      moduleNameMapper: { '^(\\.\\./)+i18n$': i18nShim, '^@taskboard/app/lib/taskDates$': taskDates, '^@taskboard/app/lib/taskDeadline$': taskDeadline, '^@taskboard/app/lib/errorText$': errorText, ...featureControlMap, '^react$': rnReact, '^react/(.*)$': `${rnReact}/$1` },
    },
  ],
};
