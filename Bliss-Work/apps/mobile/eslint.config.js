const rnFlat = require('@react-native/eslint-config/flat');

module.exports = [
  ...rnFlat,
  { ignores: ['node_modules/**', 'android/**', 'ios/**'] },
];
