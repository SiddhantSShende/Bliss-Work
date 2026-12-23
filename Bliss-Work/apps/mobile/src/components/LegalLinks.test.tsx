/**
 * MSA-14: the signed-out mobile screens link the public Privacy Policy and
 * Terms of Service (shared URLs) and open them in the system browser.
 */
import { Linking } from 'react-native';
import { act, create } from 'react-test-renderer';
import { LEGAL_URLS } from '@taskboard/shared';
import { LegalLinks } from './LegalLinks';

jest.mock('../theme/ThemeProvider', () => {
  const colors = require('../theme/themes').paletteFor('dominant', 'dark');
  return { useThemeColors: () => colors };
});

describe('LegalLinks (mobile)', () => {
  it.each([
    ['Privacy Policy', LEGAL_URLS.privacyPolicy],
    ['Terms of Service', LEGAL_URLS.termsOfService],
  ])('%s is a link that opens %s in the browser', (label, url) => {
    const open = jest.spyOn(Linking, 'openURL').mockResolvedValue(true as never);
    let tree!: ReturnType<typeof create>;
    act(() => {
      tree = create(<LegalLinks />);
    });
    const link = tree.root.findAll((n) => n.props.accessibilityRole === 'link' && n.props.accessibilityLabel === label && typeof n.props.onPress === 'function')[0];
    expect(link).toBeDefined();
    act(() => link.props.onPress());
    expect(open).toHaveBeenCalledWith(url);
    expect(url.startsWith('https://')).toBe(true);
    open.mockRestore();
  });
});
