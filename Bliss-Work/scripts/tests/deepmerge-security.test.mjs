import assert from "node:assert/strict";
import { createRequire } from "node:module";
import test from "node:test";
import deepmerge from "deepmerge";

const require = createRequire(import.meta.url);

// Regression coverage for the GHSA-gcqx-w48m-w2h4 / CVE-2026-93753 remediation:
// `deepmerge` is aliased in package.json overrides to `npm:@stackline/deepmerge`,
// which fixes the prototype-poisoning advisory that upstream deepmerge@4.3.1 (the
// latest available release) never patched. These tests fail loudly if a future
// dependency change silently drops the alias or regresses its behavior.

test("deepmerge resolves to the patched @stackline/deepmerge replacement", () => {
  const pkg = require("deepmerge/package.json");
  assert.equal(pkg.name, "@stackline/deepmerge");
});

test("rejects __proto__ prototype-pollution payloads", () => {
  const payload = JSON.parse('{"__proto__":{"polluted":"yes"}}');
  const result = deepmerge({}, payload);
  assert.equal(({}).polluted, undefined);
  assert.equal(Object.getPrototypeOf(result), Object.prototype);
});

test("rejects constructor.prototype pollution payloads", () => {
  const payload = JSON.parse('{"constructor":{"prototype":{"polluted2":"yes"}}}');
  deepmerge({}, payload);
  assert.equal(({}).polluted2, undefined);
});

test("preserves normal merge behavior required by Expo/Jest/RN CLI consumers", () => {
  assert.deepEqual(deepmerge({ a: 1, b: 2 }, { b: 3, c: 4 }), { a: 1, b: 3, c: 4 });
  assert.deepEqual(deepmerge({ a: { x: 1, y: 2 } }, { a: { y: 3, z: 4 } }), { a: { x: 1, y: 3, z: 4 } });
  assert.deepEqual(deepmerge({ a: [1, 2] }, { a: [3, 4] }), { a: [1, 2, 3, 4] });
  assert.deepEqual(deepmerge({ a: null, b: 1 }, { a: 2, c: undefined }), { a: 2, b: 1, c: undefined });
});

test("preserves Expo-style nested config merging", () => {
  const base = { expo: { name: "App", plugins: ["a", "b"], ios: { bundleIdentifier: "com.x" } } };
  const override = { expo: { plugins: ["c"], ios: { buildNumber: "2" }, android: { package: "com.x" } } };
  assert.deepEqual(deepmerge(base, override), {
    expo: {
      name: "App",
      plugins: ["a", "b", "c"],
      ios: { bundleIdentifier: "com.x", buildNumber: "2" },
      android: { package: "com.x" },
    },
  });
});
