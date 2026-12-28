import React, { useContext } from 'react';
import { AppBar as MuiAppBar, Box, IconButton, Stack, Toolbar } from '@mui/material';
import { alpha } from '@mui/material/styles';
import { useNavigate } from 'react-router-dom';
import { Logout, Menu as MenuIcon, SettingsOutlined as SettingsIcon } from '@mui/icons-material';
import { CONTENT_RAIL_MAX_WIDTH_WIDE } from '../layouts/contentRail';
import { AppContext } from '../context/main';
import { NetworkSelector } from './NetworkSelector';
import { MultiAccounts } from './Accounts';

export interface AppBarProps {
  onOpenNav?: () => void;
}

export const AppBar = ({ onOpenNav }: AppBarProps) => {
  const { logOut } = useContext(AppContext);
  const navigate = useNavigate();

  return (
    <MuiAppBar
      position="sticky"
      sx={{
        boxShadow: 'none',
        bgcolor: 'transparent',
        backgroundImage: 'none',
        pt: { xs: 2, md: 3 },
      }}
    >
      <Toolbar
        disableGutters
        sx={{
          display: 'flex',
          justifyContent: 'center',
          width: '100%',
          minHeight: { xs: 48, sm: 56 },
        }}
      >
        <Box
          sx={{
            width: '100%',
            maxWidth: CONTENT_RAIL_MAX_WIDTH_WIDE,
            mx: 'auto',
            display: 'flex',
            justifyContent: { xs: onOpenNav ? 'space-between' : 'flex-end', md: 'flex-end' },
            alignItems: 'center',
            gap: 1.5,
            borderBottom: (theme) => `1px solid ${alpha(theme.palette.divider, 0.55)}`,
            pb: 1.25,
          }}
        >
          {onOpenNav && (
            <IconButton
              size="small"
              onClick={onOpenNav}
              aria-label="Open navigation menu"
              data-testid="appbar-nav-menu-button"
              sx={{
                display: { xs: 'inline-flex', md: 'none' },
                flexShrink: 0,
                color: 'text.primary',
              }}
            >
              <MenuIcon fontSize="small" />
            </IconButton>
          )}
          <Stack
            direction="row"
            alignItems="center"
            spacing={1.5}
            flexWrap="wrap"
            sx={{ py: 0.5, rowGap: 1, minWidth: 0, maxWidth: '100%' }}
          >
            <Box sx={{ display: 'flex', alignItems: 'center', minWidth: 0, maxWidth: '100%' }}>
              <MultiAccounts />
            </Box>
            <Box sx={{ display: 'flex', alignItems: 'center' }}>
              <NetworkSelector />
            </Box>
            <Stack direction="row" spacing={0.5} alignItems="center">
              <IconButton size="small" onClick={() => navigate('/settings')} sx={{ color: 'text.primary' }}>
                <SettingsIcon fontSize="small" />
              </IconButton>

              <IconButton
                size="small"
                onClick={async () => {
                  await logOut();
                  navigate('/');
                }}
                sx={{ color: 'text.primary' }}
              >
                <Logout fontSize="small" />
              </IconButton>
            </Stack>
          </Stack>
        </Box>
      </Toolbar>
    </MuiAppBar>
  );
};
