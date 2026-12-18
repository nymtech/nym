export const APP_LAYOUT_SIDEBAR_BREAKPOINT = 'md' as const;

export const APP_LAYOUT_SIDEBAR_WIDTH_MD = 240;
export const APP_LAYOUT_SIDEBAR_WIDTH_LG = 300;

export const APP_LAYOUT_GRID_COLUMNS = {
  xs: '1fr',
  md: `${APP_LAYOUT_SIDEBAR_WIDTH_MD}px minmax(0, 1fr)`,
  lg: `${APP_LAYOUT_SIDEBAR_WIDTH_LG}px minmax(0, 1fr)`,
} as const;

export const APP_LAYOUT_SIDEBAR_DISPLAY = {
  xs: 'none',
  md: 'flex',
} as const;

export const APP_LAYOUT_DRAWER_DISPLAY = {
  xs: 'block',
  md: 'none',
} as const;

export const shouldCloseMobileNav = (isDesktopSidebarVisible: boolean, isMobileNavOpen: boolean): boolean =>
  isDesktopSidebarVisible && isMobileNavOpen;
