// Scratch-only probe (not part of the repo): exercises the two Jest 29 code paths that call glob.sync()
// through the patched interop (jest-runtime findSiblingsWithFileExtension, @jest/reporters coverage glob).
import fs from 'fs';
import os from 'os';
import path from 'path';

describe('jest 29 + glob 14', () => {
  it('jest-runtime helpers: missing-extension hint uses glob.sync', () => {
    const { findSiblingsWithFileExtension } = require(path.resolve(process.cwd(), '../../node_modules/jest-runtime/build/helpers.js'));
    const d = fs.mkdtempSync(path.join(os.tmpdir(), 'jr-'));
    fs.writeFileSync(path.join(d, 'thing.json'), '{}');
    const msg = findSiblingsWithFileExtension(['js'], path.join(d, 'from.js'), './thing');
    expect(msg).toContain('However, Jest was able to find');
    expect(msg).toContain('./thing.json');
  });
  it('requiring a missing module without extension yields a clean "Cannot find module" error', () => {
    expect(() => require('./definitely-missing-module')).toThrow(/Cannot find module/);
  });
  it('real jest resolution failure for an extension-less import lists the sibling file (end-to-end through patched jest-runtime)', () => {
    let msg = '';
    try { require('./sibling-without-known-ext'); } catch (e) { msg = String((e as Error).message); }
    expect(msg).toContain('Cannot find module');
    expect(msg).toContain('However, Jest was able to find');
    expect(msg).toContain('sibling-without-known-ext.dat');
  });
  it('babel-plugin-istanbul / test-exclude 8 builds an include/exclude matcher', () => {
    const TestExclude = require('test-exclude');
    const te = new TestExclude({ cwd: process.cwd(), include: ['src/**'], exclude: ['**/*.test.*'], extension: ['.ts', '.tsx'] });
    expect(te.shouldInstrument(path.join(process.cwd(), 'src/foo.ts'))).toBe(true);
    expect(te.shouldInstrument(path.join(process.cwd(), 'src/foo.test.ts'))).toBe(false);
    expect(Array.isArray(te.globSync(process.cwd()))).toBe(true);
  });
  it('jest-config project glob expansion uses glob.sync', () => {
    const { sync } = require('glob');
    expect(typeof sync).toBe('function');
    expect(sync('package.json', { cwd: process.cwd() })).toEqual(['package.json']);
  });
});
