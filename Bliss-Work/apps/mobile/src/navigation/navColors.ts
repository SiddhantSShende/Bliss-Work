export const NAV_DARK_BACKGROUND = '#000000';
export const NAV_DARK_FOREGROUND = '#FFFFFF';
// A soft off-white with a faint lavender cast, so the pill reads as a surface rather than a hole in the page.
export const NAV_LIGHT_BACKGROUND = '#F7F5FA';
export const NAV_LIGHT_FOREGROUND = '#000000';

export function navColorsFor(isDark: boolean) {
  return isDark
    ? { background: NAV_DARK_BACKGROUND, foreground: NAV_DARK_FOREGROUND }
    : { background: NAV_LIGHT_BACKGROUND, foreground: NAV_LIGHT_FOREGROUND };
}
