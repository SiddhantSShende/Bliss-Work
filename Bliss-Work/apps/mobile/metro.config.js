const { getDefaultConfig } = require('expo/metro-config');
const fs = require('node:fs');
const path = require('node:path');

const projectRoot = __dirname;
const workspaceRoot = path.resolve(projectRoot, '../..');

const config = getDefaultConfig(projectRoot);

config.watchFolders = [workspaceRoot];

config.resolver.nodeModulesPaths = [
  path.resolve(projectRoot, 'node_modules'),
  path.resolve(workspaceRoot, 'node_modules'),
];

// NOTE: hierarchical lookup stays ON. @expo/metro ships its own nested metro-runtime
// (node_modules/@expo/metro/node_modules), which is only reachable by walking up from
// the requiring file. Disabling it made `expo` fail to bundle with
// "Unable to resolve module metro-runtime/src/modules/HMRClient.js".

// A few pure helpers in packages/app (errorText, mailView, mailActions, dateRange, relativeTime, taskDates, taskDeadline) are not listed
// in that package's `exports` map, and the shared package is off-limits to mobile
// work. Resolve them by file path here so Metro doesn't warn per import.
const appLib = path.resolve(workspaceRoot, 'packages/app/src/lib');
const SHARED_APP_LIB = new Set(['errorText', 'mailView', 'mailActions', 'dateRange', 'relativeTime', 'taskDates', 'taskDeadline']);
// Only the React-free modules of lib/featureControl: the Provider/Route/Gate files there use DOM + react-router
// and must never be bundled into the app.
const FEATURE_CONTROL_MODULES = new Set(['schema', 'cache', 'controller', 'effective', 'version', 'catalogue']);
const upstreamResolve = config.resolver.resolveRequest;

// The shared i18n module loads its catalogs with Vite's `import.meta.glob`, which Metro cannot
// run, and the shared libraries above import it. Whoever imports it ('../i18n', '@taskboard/app/i18n',
// …), hand back mobile's React Native version (src/i18n/index.ts) — same exports, same init options.
const sharedI18n = path.resolve(workspaceRoot, 'packages/app/src/i18n/index.ts');
const mobileI18n = path.resolve(projectRoot, 'src/i18n/index.ts');

// The lockfile can hold two copies of these (apps/mobile's own, the ones autolinked into the Android/iOS
// binary, and a hoisted newer one at the repo root that packages like @react-navigation resolve to), OR
// npm can hoist all of them to the workspace root so apps/mobile/node_modules does not contain them at all.
// The native-view libraries register views by name at startup, so loading both throws
// "Tried to register two views with the same name RNCSafeAreaProvider / RNSVGCircle ..."; two copies of
// react would split hooks/context. Pin every import (root and subpaths) to ONE copy: the first directory
// found walking node_modules up from projectRoot — exactly Node's lookup from the app root. That prefers
// the workspace-local install when present and transparently uses the root-hoisted install when not.
const SINGLETONS = [
  'react-native-safe-area-context',
  'react-native-screens',
  'react-native-svg',
  'react-native',
  'react',
];
const singletonDirCache = new Map();
const singletonDir = (name) => {
  const cached = singletonDirCache.get(name);
  if (cached) return cached;
  for (let dir = projectRoot; ; dir = path.dirname(dir)) {
    const candidate = path.join(dir, 'node_modules', name);
    if (fs.existsSync(path.join(candidate, 'package.json'))) {
      singletonDirCache.set(name, candidate);
      return candidate;
    }
    if (path.dirname(dir) === dir) break;
  }
  throw new Error(`metro.config: singleton "${name}" not found in node_modules from ${projectRoot} upwards`);
};

config.resolver.resolveRequest = (context, moduleName, platform) => {
  const singleton = SINGLETONS.find((n) => moduleName === n || moduleName.startsWith(`${n}/`));
  if (singleton) {
    const target = singletonDir(singleton) + moduleName.slice(singleton.length);
    return (upstreamResolve ?? context.resolveRequest)(context, target, platform);
  }
  const m = /^@taskboard\/app\/lib\/(\w+)$/.exec(moduleName);
  if (m && SHARED_APP_LIB.has(m[1])) {
    return { type: 'sourceFile', filePath: path.join(appLib, `${m[1]}.ts`) };
  }
  // Remote-configuration core (framework-free: schema, cache, controller, effective, version, catalogue).
  const fc = /^@taskboard\/app\/lib\/featureControl\/(\w+)$/.exec(moduleName);
  if (fc && FEATURE_CONTROL_MODULES.has(fc[1])) {
    return { type: 'sourceFile', filePath: path.join(appLib, 'featureControl', `${fc[1]}.ts`) };
  }
  const resolved = (upstreamResolve ?? context.resolveRequest)(context, moduleName, platform);
  if (resolved.type === 'sourceFile' && resolved.filePath === sharedI18n) {
    return { type: 'sourceFile', filePath: mobileI18n };
  }
  return resolved;
};

module.exports = config;
