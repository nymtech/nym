import {
  APP_LAYOUT_DRAWER_DISPLAY,
  APP_LAYOUT_GRID_COLUMNS,
  APP_LAYOUT_SIDEBAR_BREAKPOINT,
  APP_LAYOUT_SIDEBAR_DISPLAY,
  APP_LAYOUT_SIDEBAR_WIDTH_LG,
  APP_LAYOUT_SIDEBAR_WIDTH_MD,
  shouldCloseMobileNav,
} from './layoutConfig';

describe('AppLayout responsive navigation config', () => {
  it('shows a persistent compact sidebar starting at md (900px) and full width at lg (1200px)', () => {
    expect(APP_LAYOUT_SIDEBAR_BREAKPOINT).toBe('md');
    expect(APP_LAYOUT_SIDEBAR_WIDTH_MD).toBe(240);
    expect(APP_LAYOUT_SIDEBAR_WIDTH_LG).toBe(300);
    expect(APP_LAYOUT_GRID_COLUMNS).toStrictEqual({
      xs: '1fr',
      md: '240px minmax(0, 1fr)',
      lg: '300px minmax(0, 1fr)',
    });
  });

  it('switches cleanly between drawer below md and persistent sidebar at md and above', () => {
    expect(APP_LAYOUT_SIDEBAR_DISPLAY).toStrictEqual({ xs: 'none', md: 'flex' });
    expect(APP_LAYOUT_DRAWER_DISPLAY).toStrictEqual({ xs: 'block', md: 'none' });
  });

  it('closes the mobile navigation drawer when viewport grows to desktop sidebar breakpoint', () => {
    expect(shouldCloseMobileNav(true, true)).toBe(true);
    expect(shouldCloseMobileNav(true, false)).toBe(false);
    expect(shouldCloseMobileNav(false, true)).toBe(false);
    expect(shouldCloseMobileNav(false, false)).toBe(false);
  });
});
