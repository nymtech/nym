import { test, expect } from '@playwright/test';
import { familyMockUrl } from './shared/families';

test.describe('Responsive navigation layout', () => {
  test('shows full sidebar at lg (1280px) and compact sidebar at md (960px)', async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 720 });
    await page.goto(familyMockUrl('owner'));

    const sidebar = page.getByTestId('desktop-nav-sidebar');
    const menuButton = page.getByTestId('appbar-nav-menu-button');

    await expect(sidebar).toBeVisible({ timeout: 30_000 });
    await expect(menuButton).toBeHidden();
    await expect(sidebar.getByText('Balance')).toBeVisible();
    await expect(sidebar.getByText('Delegation')).toBeVisible();
    await expect(sidebar.getByText('Bonding')).toBeVisible();
    await expect(sidebar.getByText('Family')).toBeVisible();

    const lgBox = await sidebar.boundingBox();
    expect(lgBox?.width).toBeCloseTo(300, 0);

    // Half-screen 1080p tiled window (~960px) stays in md breakpoint with compact sidebar visible.
    await page.setViewportSize({ width: 960, height: 720 });
    await expect(sidebar).toBeVisible();
    await expect(menuButton).toBeHidden();
    await expect(sidebar.getByText('Delegation')).toBeVisible();

    const mdBox = await sidebar.boundingBox();
    expect(mdBox?.width).toBeCloseTo(240, 0);
  });

  test('switches to AppBar menu button and temporary Drawer below md (< 900px)', async ({ page }) => {
    await page.setViewportSize({ width: 760, height: 720 });
    await page.goto(familyMockUrl('owner'));

    const sidebar = page.getByTestId('desktop-nav-sidebar');
    const menuButton = page.getByTestId('appbar-nav-menu-button');
    const drawer = page.getByTestId('mobile-nav-drawer');

    await expect(menuButton).toBeVisible({ timeout: 30_000 });
    await expect(sidebar).toBeHidden();
    await expect(drawer).toBeHidden();

    // Open temporary drawer and verify all primary navigation routes are accessible.
    await menuButton.click();
    await expect(drawer).toBeVisible();
    await expect(drawer.getByText('Balance')).toBeVisible();
    await expect(drawer.getByText('Delegation')).toBeVisible();
    await expect(drawer.getByText('Bonding')).toBeVisible();
    await expect(drawer.getByText('Family')).toBeVisible();

    // Selecting a route closes the drawer.
    await drawer.getByText('Family').click();
    await expect(drawer).toBeHidden();

    // Re-open drawer, then widen viewport past md: drawer auto-closes and persistent sidebar returns.
    await menuButton.click();
    await expect(drawer).toBeVisible();
    await page.setViewportSize({ width: 1024, height: 720 });
    await expect(drawer).toBeHidden();
    await expect(sidebar).toBeVisible();

    // Narrow back below md: drawer must stay closed, proving state cleared rather than only being CSS-hidden.
    await page.setViewportSize({ width: 760, height: 720 });
    await expect(drawer).toBeHidden();
    await expect(menuButton).toBeVisible();
  });

  test('truncates long account names inside the AppBar pill at md (960px) without clipping', async ({ page }) => {
    await page.setViewportSize({ width: 960, height: 720 });
    await page.goto(familyMockUrl('owner'));

    const sidebar = page.getByTestId('desktop-nav-sidebar');
    await expect(sidebar).toBeVisible({ timeout: 30_000 });

    const accountButton = page.getByRole('button', { name: /Account 1/i });
    await expect(accountButton).toBeVisible();

    const metrics = await accountButton.evaluate((btn) => {
      const label = btn.querySelector('span:not(.MuiButton-startIcon):not(.MuiTouchRipple-root)');
      if (!label) return null;
      label.textContent = 'VeryLongRenamedWalletAccountNameThatExceedsMediumBreakpointWidth'.repeat(3);
      const btnRect = btn.getBoundingClientRect();
      const labelStyle = window.getComputedStyle(label);
      return {
        btnRight: btnRect.right,
        viewportWidth: window.innerWidth,
        labelScrollWidth: label.scrollWidth,
        labelClientWidth: label.clientWidth,
        textOverflow: labelStyle.textOverflow,
      };
    });

    expect(metrics).not.toBeNull();
    expect(metrics!.btnRight).toBeLessThanOrEqual(metrics!.viewportWidth);
    expect(metrics!.labelScrollWidth).toBeGreaterThan(metrics!.labelClientWidth);
    expect(metrics!.textOverflow).toBe('ellipsis');
  });
});
