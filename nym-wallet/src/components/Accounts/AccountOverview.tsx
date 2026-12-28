import React from 'react';
import { Box, Button } from '@mui/material';
import { AccountEntry } from '@nymproject/types';
import { AccountAvatar } from './AccountAvatar';
import { headerControlPillSx } from '../headerControlPillSx';

export const AccountOverview = ({ account, onClick }: { account: AccountEntry; onClick: () => void }) => (
  <Button
    startIcon={<AccountAvatar name={account.id} small />}
    sx={[
      ...(Array.isArray(headerControlPillSx) ? headerControlPillSx : [headerControlPillSx]),
      {
        minWidth: 0,
        maxWidth: '100%',
        overflow: 'hidden',
        textOverflow: 'ellipsis',
        whiteSpace: 'nowrap',
        '& .MuiButton-startIcon': {
          flexShrink: 0,
        },
      },
    ]}
    color="inherit"
    onClick={onClick}
    title={account.id}
  >
    <Box
      component="span"
      sx={{
        minWidth: 0,
        overflow: 'hidden',
        textOverflow: 'ellipsis',
        whiteSpace: 'nowrap',
      }}
    >
      {account.id}
    </Box>
  </Button>
);
