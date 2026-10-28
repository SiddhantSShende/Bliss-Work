import * as fs from 'node:fs';
import * as path from 'node:path';

/**
 * The launcher's long-press popup is drawn by the launcher from the app's declared shortcuts. These checks pin what the
 * app declares: ONE "Quick send" entry that opens the card — never the old per-flow rows.
 */
const RES = path.join(__dirname, '../../../android/app/src/main/res');
const read = (rel: string) => fs.readFileSync(path.join(RES, rel), 'utf8');
const shortcuts = read('xml/shortcuts.xml').replace(/<!--[\s\S]*?-->/g, '');
const strings = read('values/strings.xml');

describe('launcher long-press shortcuts', () => {
  it('declares exactly one shortcut', () => {
    expect(shortcuts.match(/<shortcut\b/g)).toHaveLength(1);
  });

  it('it is "Quick send" and starts the quick-action card, not the normal app', () => {
    expect(shortcuts).toContain('android:shortcutId="blisswork_quick_access"');
    expect(shortcuts).toContain('@string/shortcut_quick_short');
    expect(shortcuts).toContain('android:targetClass="com.mayank2109.blissworkmobile.QuickActionActivity"');
    expect(shortcuts).not.toContain('MainActivity');
    expect(strings).toMatch(/<string name="shortcut_quick_short">Quick send<\/string>/);
  });

  it('opens on the first tab, a mode the card accepts', () => {
    expect(shortcuts).toMatch(/QUICK_MODE" android:value="chat"/);
  });

  it('the old "Quick Chat", "Quick Channel message" and "New Task" entries are gone', () => {
    for (const gone of ['Quick Chat', 'Quick Channel message', 'New Task']) {
      expect(strings).not.toContain(gone);
      expect(shortcuts).not.toContain(gone);
    }
    for (const id of ['blisswork_chats', 'blisswork_channels', 'blisswork_tasks']) expect(shortcuts).not.toContain(id);
  });

  it('no launcher label carries the words "BlissWork Quick Access"', () => {
    expect(strings).not.toContain('Quick Access');
    expect(shortcuts).not.toContain('Quick Access');
  });

  it('every resource the shortcut points at exists', () => {
    expect(fs.existsSync(path.join(RES, 'drawable/ic_shortcut_quick.xml'))).toBe(true);
    for (const name of ['shortcut_quick_short', 'shortcut_quick_long', 'shortcut_disabled']) expect(strings).toContain(`name="${name}"`);
  });

  it('the manifest still hands the launcher activity this shortcuts file', () => {
    const manifest = fs.readFileSync(path.join(RES, '../AndroidManifest.xml'), 'utf8');
    expect(manifest).toContain('android:name="android.app.shortcuts" android:resource="@xml/shortcuts"');
  });
});
