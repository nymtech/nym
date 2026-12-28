import React, { useCallback, useContext, useEffect, useState } from 'react';
import { NymWordmark } from '@nymproject/react/logo/NymWordmark';
import { Box, Divider, Drawer, IconButton, Stack, Typography, useMediaQuery } from '@mui/material';
import type { Theme } from '@mui/material/styles';
import { alpha } from '@mui/material/styles';
import { Close as CloseIcon } from '@mui/icons-material';
import { AppContext } from 'src/context';
import { usePendingInviteCountForNodes } from 'src/context/families';
import { useControlledNodeIds } from 'src/hooks/useControlledNodeIds';
import { AppBar, AppSessionLoadingOverlay, Nav } from '../components';
import {
  APP_LAYOUT_DRAWER_DISPLAY,
  APP_LAYOUT_GRID_COLUMNS,
  APP_LAYOUT_SIDEBAR_BREAKPOINT,
  APP_LAYOUT_SIDEBAR_DISPLAY,
  shouldCloseMobileNav,
} from './layoutConfig';

const SidebarContent = ({
  appVersion,
  familyInviteCount,
  onNavigate,
  onClose,
}: {
  appVersion?: string;
  familyInviteCount: number;
  onNavigate?: () => void;
  onClose?: () => void;
}) => (
  <Box
    sx={{
      display: 'flex',
      flexDirection: 'column',
      justifyContent: 'space-between',
      height: '100%',
      minHeight: 0,
      overflowY: 'auto',
      overflowX: 'hidden',
      scrollbarGutter: 'stable',
      px: { xs: 2.5, md: 2, lg: 3 },
      py: 3,
    }}
  >
    <Stack
      spacing={{ xs: 2.5, md: 2, lg: 3 }}
      sx={{
        p: { xs: 2.5, md: 2, lg: 3 },
        borderRadius: '16px',
        bgcolor: 'nym.nymWallet.nav.background',
        border: (t) =>
          t.palette.mode === 'light'
            ? `1px solid ${alpha(t.palette.common.black, 0.08)}`
            : `1px solid ${t.palette.divider}`,
        boxShadow: (t) => t.palette.nym.nymWallet.shadows.medium,
      }}
    >
      <Stack direction="row" alignItems="center" justifyContent="space-between" spacing={1.5}>
        <NymWordmark height={16} />
        {onClose && (
          <IconButton size="small" onClick={onClose} aria-label="Close navigation menu" sx={{ color: 'text.primary' }}>
            <CloseIcon fontSize="small" />
          </IconButton>
        )}
      </Stack>
      <Divider />
      <Nav onNavigate={onNavigate} familyInviteCount={familyInviteCount} />
    </Stack>
    <Stack spacing={1} sx={{ px: 1, pt: 3 }}>
      <Typography variant="caption" sx={{ color: 'nym.text.muted', textTransform: 'uppercase', letterSpacing: 1 }}>
        Nym Wallet
      </Typography>
      {appVersion ? <Typography sx={{ color: 'text.secondary', fontSize: 14 }}>Version {appVersion}</Typography> : null}
    </Stack>
  </Box>
);

export const ApplicationLayout: FCWithChildren = ({ children }) => {
  const { isLoading, loadingPresentation, loadingOverlayTitle, loadingOverlaySubtitle, appVersion } =
    useContext(AppContext);
  const [mobileNavOpen, setMobileNavOpen] = useState(false);
  const isMdUp = useMediaQuery((t: Theme) => t.breakpoints.up(APP_LAYOUT_SIDEBAR_BREAKPOINT));
  const controlledNodeIds = useControlledNodeIds();
  const familyInviteCount = usePendingInviteCountForNodes(controlledNodeIds);

  useEffect(() => {
    if (shouldCloseMobileNav(isMdUp, mobileNavOpen)) {
      setMobileNavOpen(false);
    }
  }, [isMdUp, mobileNavOpen]);

  const handleOpenMobileNav = useCallback(() => setMobileNavOpen(true), []);
  const handleCloseMobileNav = useCallback(() => setMobileNavOpen(false), []);

  const showAppOverlay = isLoading && loadingPresentation === 'app-overlay';

  return (
    <>
      {showAppOverlay && <AppSessionLoadingOverlay title={loadingOverlayTitle} subtitle={loadingOverlaySubtitle} />}
      <Drawer
        anchor="left"
        variant="temporary"
        open={mobileNavOpen}
        onClose={handleCloseMobileNav}
        sx={{
          display: APP_LAYOUT_DRAWER_DISPLAY,
          '& .MuiDrawer-paper': {
            width: 'min(300px, 85vw)',
            boxSizing: 'border-box',
            backgroundImage: 'none',
            background: (t) =>
              t.palette.mode === 'dark'
                ? `linear-gradient(180deg, ${t.palette.nym.nymWallet.topNav.background} 0%, ${t.palette.background.default} 100%)`
                : t.palette.background.default,
          },
        }}
        PaperProps={{
          'aria-label': 'Navigation menu',
          'data-testid': 'mobile-nav-drawer',
        }}
      >
        <SidebarContent
          appVersion={appVersion}
          familyInviteCount={familyInviteCount}
          onNavigate={handleCloseMobileNav}
          onClose={handleCloseMobileNav}
        />
      </Drawer>
      <Box
        sx={{
          height: '100vh',
          maxHeight: '100vh',
          width: '100%',
          maxWidth: '100vw',
          overflow: 'hidden',
          display: 'grid',
          gridTemplateColumns: APP_LAYOUT_GRID_COLUMNS,
          background: (t) =>
            t.palette.mode === 'dark'
              ? `linear-gradient(180deg, ${t.palette.nym.nymWallet.topNav.background} 0%, ${t.palette.background.default} 100%)`
              : t.palette.background.default,
        }}
      >
        <Box
          component="aside"
          aria-label="Sidebar navigation"
          data-testid="desktop-nav-sidebar"
          sx={{
            display: APP_LAYOUT_SIDEBAR_DISPLAY,
            flexDirection: 'column',
            height: '100%',
            minHeight: 0,
            overflow: 'hidden',
          }}
        >
          <SidebarContent appVersion={appVersion} familyInviteCount={familyInviteCount} />
        </Box>
        <Box
          sx={{
            minWidth: 0,
            maxWidth: '100%',
            height: '100%',
            minHeight: 0,
            overflow: 'hidden',
            display: 'flex',
            flexDirection: 'column',
            px: { xs: 2, md: 3, xl: 4 },
            pb: { xs: 3, md: 4 },
          }}
        >
          <AppBar onOpenNav={handleOpenMobileNav} />
          <Box
            sx={{
              flex: '1 1 auto',
              minHeight: 0,
              overflowY: 'auto',
              overflowX: 'hidden',
              pr: { xs: 0, md: 1 },
              scrollbarGutter: 'stable',
            }}
          >
            {children}
          </Box>
        </Box>
      </Box>
    </>
  );
};
