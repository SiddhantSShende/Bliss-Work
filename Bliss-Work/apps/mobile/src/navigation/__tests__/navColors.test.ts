import {
  NAV_DARK_BACKGROUND,
  NAV_DARK_FOREGROUND,
  NAV_LIGHT_BACKGROUND,
  NAV_LIGHT_FOREGROUND,
  navColorsFor,
} from '../navColors';

describe('theme-aware navigation colours', () => {
  it('uses pure black with white icons in dark mode', () => {
    expect(navColorsFor(true)).toEqual({
      background: NAV_DARK_BACKGROUND,
      foreground: NAV_DARK_FOREGROUND,
    });
    expect(navColorsFor(true)).toEqual({ background: '#000000', foreground: '#FFFFFF' });
  });

  it('uses a soft off-white with black icons in light mode', () => {
    expect(navColorsFor(false)).toEqual({
      background: NAV_LIGHT_BACKGROUND,
      foreground: NAV_LIGHT_FOREGROUND,
    });
    expect(navColorsFor(false)).toEqual({ background: '#F7F5FA', foreground: '#000000' });
  });
});
