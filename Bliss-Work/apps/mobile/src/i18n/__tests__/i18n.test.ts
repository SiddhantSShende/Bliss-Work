import * as fs from 'node:fs';
import * as path from 'node:path';
import i18n, { AVAILABLE_LOCALES, DEFAULT_LOCALE, NAMESPACES } from '../index';

const SHARED_EN = path.resolve(__dirname, '../../../../../packages/app/src/i18n/locales/en');
const onDisk = () => fs.readdirSync(SHARED_EN).filter((f) => f.endsWith('.json')).map((f) => f.slice(0, -'.json'.length)).sort();

describe('mobile i18n', () => {
  it('loads every English catalog the shared package ships (add new ones to src/i18n/index.ts)', () => {
    expect([...NAMESPACES].sort()).toEqual(onDisk());
  });
  it('is initialised in English with the same defaults as the shared module', () => {
    expect(DEFAULT_LOCALE).toBe('en');
    expect(AVAILABLE_LOCALES).toEqual(['en']);
    expect(i18n.language).toBe('en');
    expect(i18n.options.defaultNS).toBe('common');
  });
  it('resolves real strings from the catalogs, and falls back to the key for an unknown one', () => {
    const common = JSON.parse(fs.readFileSync(path.join(SHARED_EN, 'common.json'), 'utf8')) as Record<string, unknown>;
    const firstString = Object.entries(common).find(([, v]) => typeof v === 'string') as [string, string] | undefined;
    expect(firstString).toBeDefined();
    expect(i18n.t(firstString![0], { ns: 'common' })).toBe(firstString![1]);
    expect(i18n.t('definitely.not.a.key', { ns: 'common' })).toBe('definitely.not.a.key');
  });
});
