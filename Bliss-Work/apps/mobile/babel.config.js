// packages/shared/src/logging.ts reads Vite's `import.meta.env` for its dev/prod log level. Neither Metro (Hermes)
// nor Jest can run `import.meta`, and there is no Vite env on a phone, so it becomes an empty object here.
const importMetaToEmptyObject = ({ types: t }) => ({
  visitor: {
    MetaProperty(path) {
      if (path.node.meta.name === 'import' && path.node.property.name === 'meta') path.replaceWith(t.objectExpression([]));
    },
  },
});

module.exports = {
  presets: ['module:@react-native/babel-preset'],
  plugins: [
    '@babel/plugin-transform-export-namespace-from',
    importMetaToEmptyObject,
  ],
};
