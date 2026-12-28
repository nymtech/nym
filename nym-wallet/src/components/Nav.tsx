import React, { useContext, useMemo } from 'react';
import { useLocation, useNavigate } from 'react-router-dom';
import { Divider, List, ListItemButton, ListItemIcon, ListItemText, Stack, Typography } from '@mui/material';
import type { Theme } from '@mui/material/styles';
import { alpha } from '@mui/material/styles';
import {
  AccountBalanceWalletOutlined,
  Description,
  GroupsOutlined,
  Settings,
  VpnKeyOutlined,
} from '@mui/icons-material';
import { safeOpenUrl } from 'src/utils/safeOpenUrl';
import { usePendingInviteCountForNodes } from 'src/context/families';
import { useControlledNodeIds } from 'src/hooks/useControlledNodeIds';
import { InviteNotificationBadge } from 'src/components/Families/InviteNotificationBadge';
import { AppContext } from '../context/main';
import { Delegate, Bonding } from '../svg-icons';

const activeNavPrimaryColor = (theme: Theme) =>
  theme.palette.mode === 'dark' ? theme.palette.common.white : theme.palette.grey[900];

export interface NavProps {
  onNavigate?: () => void;
  familyInviteCount?: number;
}

export const Nav = ({ onNavigate, familyInviteCount: familyInviteCountProp }: NavProps) => {
  const location = useLocation();
  const navigate = useNavigate();

  const { isAdminAddress } = useContext(AppContext);

  // Pending family invites that still need a decision, surfaced as a badge on the
  // Family nav entry so operators notice them from anywhere in the wallet.
  // When ApplicationLayout supplies familyInviteCount, skip duplicate lookups in the
  // mobile drawer so opening navigation does not re-query node details or invites.
  const controlledNodeIds = useControlledNodeIds(familyInviteCountProp === undefined);
  const fetchedFamilyInviteCount = usePendingInviteCountForNodes(controlledNodeIds);
  const familyInviteCount = familyInviteCountProp ?? fetchedFamilyInviteCount;

  const routesSchema = useMemo(
    () => [
      {
        label: 'Balance',
        description: 'Portfolio',
        route: '/balance',
        Icon: AccountBalanceWalletOutlined,
        onClick: () => {
          navigate('/balance');
          onNavigate?.();
        },
      },
      {
        label: 'Delegation',
        description: 'Stake and manage rewards',
        route: '/delegation',
        Icon: Delegate,
        onClick: () => {
          navigate('/delegation');
          onNavigate?.();
        },
      },
      {
        label: 'Bonding',
        description: 'Run operator workflows',
        route: '/bonding',
        Icon: Bonding,
        onClick: () => {
          navigate('/bonding');
          onNavigate?.();
        },
      },
      {
        label: 'Family',
        description: 'Manage node families',
        route: '/family',
        Icon: GroupsOutlined,
        onClick: () => {
          navigate('/family');
          onNavigate?.();
        },
      },
      {
        label: 'Docs',
        description: 'Internal wallet notes',
        route: '/docs',
        Icon: Description,
        mode: 'dev',
        onClick: () => {
          navigate('/docs');
          onNavigate?.();
        },
      },
      {
        label: 'Admin',
        description: 'Network management',
        route: '/admin',
        Icon: Settings,
        mode: 'admin',
        onClick: () => {
          navigate('/admin');
          onNavigate?.();
        },
      },
    ],
    [navigate, onNavigate],
  );

  const ecosystemLinks = useMemo(
    () => [
      {
        label: 'NymVPN',
        description: 'Plans and subscribe',
        href: 'https://nym.com/pricing',
        Icon: VpnKeyOutlined,
      },
    ],
    [],
  );

  return (
    <Stack spacing={1.5}>
      <Typography variant="caption" sx={{ color: 'nym.text.muted', textTransform: 'uppercase', letterSpacing: 1 }}>
        Navigation
      </Typography>
      <List
        disablePadding
        sx={{
          width: '100%',
          display: 'flex',
          flexDirection: 'column',
          gap: 1,
        }}
      >
        {routesSchema
          .filter(({ mode }) => {
            if (!mode) {
              return true;
            }
            switch (mode) {
              case 'admin':
                return isAdminAddress;
              case 'dev':
                return isAdminAddress;
              default:
                return false;
            }
          })
          .map(({ Icon, onClick, label, route, description }) => {
            const isActive = route ? location.pathname.startsWith(route) : false;

            return (
              <ListItemButton
                key={label}
                onClick={onClick}
                sx={{
                  px: { xs: 2, md: 1.5, lg: 2 },
                  py: { xs: 2, md: 1.5, lg: 2 },
                  borderRadius: '10px',
                  alignItems: 'flex-start',
                  border: (theme) => {
                    if (isActive) {
                      return `1px solid ${theme.palette.primary.main}`;
                    }
                    if (theme.palette.mode === 'dark') {
                      return '1px solid rgba(255,255,255,0.06)';
                    }
                    return `1px solid ${alpha(theme.palette.common.black, 0.08)}`;
                  },
                  backgroundColor: (theme) => {
                    if (isActive) {
                      return `${theme.palette.primary.main}12`;
                    }

                    return theme.palette.mode === 'dark'
                      ? 'rgba(255,255,255,0.02)'
                      : alpha(theme.palette.common.black, 0.02);
                  },
                  '&:hover': {
                    backgroundColor: (theme) =>
                      isActive ? `${theme.palette.primary.main}18` : theme.palette.nym.nymWallet.hover.background,
                  },
                }}
              >
                <ListItemIcon
                  sx={{
                    minWidth: { xs: 40, md: 32, lg: 40 },
                    mt: 0.5,
                    color: isActive ? 'primary.main' : 'text.primary',
                  }}
                >
                  {label === 'Family' ? (
                    <InviteNotificationBadge
                      badgeContent={familyInviteCount}
                      overlap="circular"
                      data-testid="nav-family-invite-badge"
                    >
                      <Icon sx={{ fontSize: 20, color: 'inherit' }} />
                    </InviteNotificationBadge>
                  ) : (
                    <Icon sx={{ fontSize: 20, color: 'inherit' }} />
                  )}
                </ListItemIcon>
                <ListItemText
                  sx={{
                    margin: 0,
                    '& .MuiListItemText-primary': {
                      fontSize: 14,
                      fontWeight: 600,
                      lineHeight: 1.2,
                      color: (theme) => (isActive ? activeNavPrimaryColor(theme) : theme.palette.text.primary),
                    },
                    '& .MuiListItemText-secondary': {
                      mt: 0.5,
                      fontSize: 12,
                      lineHeight: 1.35,
                      color: 'text.secondary',
                    },
                  }}
                  primary={label}
                  secondary={description}
                />
              </ListItemButton>
            );
          })}
        <Divider sx={{ my: 0.5, borderColor: 'divider' }} />
        <Typography variant="caption" sx={{ color: 'nym.text.muted', textTransform: 'uppercase', letterSpacing: 1 }}>
          Ecosystem
        </Typography>
        {ecosystemLinks.map(({ Icon, label, description, href }) => (
          <ListItemButton
            key={label}
            onClick={() => {
              onNavigate?.();
              safeOpenUrl(href).catch(() => {
                /* opener unavailable or user cancelled */
              });
            }}
            sx={{
              px: { xs: 2, md: 1.5, lg: 2 },
              py: { xs: 2, md: 1.5, lg: 2 },
              borderRadius: '10px',
              alignItems: 'flex-start',
              border: (theme) =>
                theme.palette.mode === 'dark'
                  ? '1px solid rgba(255,255,255,0.06)'
                  : `1px solid ${alpha(theme.palette.common.black, 0.08)}`,
              backgroundColor: (theme) =>
                theme.palette.mode === 'dark' ? 'rgba(255,255,255,0.02)' : alpha(theme.palette.common.black, 0.02),
              '&:hover': {
                backgroundColor: (theme) => theme.palette.nym.nymWallet.hover.background,
              },
            }}
          >
            <ListItemIcon
              sx={{
                minWidth: { xs: 40, md: 32, lg: 40 },
                mt: 0.5,
                color: 'primary.main',
              }}
            >
              <Icon sx={{ fontSize: 20, color: 'inherit' }} />
            </ListItemIcon>
            <ListItemText
              sx={{
                margin: 0,
                '& .MuiListItemText-primary': {
                  fontSize: 14,
                  fontWeight: 600,
                  lineHeight: 1.2,
                  color: 'text.primary',
                },
                '& .MuiListItemText-secondary': {
                  mt: 0.5,
                  fontSize: 12,
                  lineHeight: 1.35,
                  color: 'text.secondary',
                },
              }}
              primary={label}
              secondary={description}
            />
          </ListItemButton>
        ))}
      </List>
    </Stack>
  );
};
