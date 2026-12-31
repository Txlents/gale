import { test, expect, type Page } from '@playwright/test';

const serverLink = (page: Page) => page.locator('nav a[href="/server"]');
const dot = (page: Page) => serverLink(page).locator('[data-badge]');

test.describe('navbar server badge', () => {
	test('shows whether the server has the published mods without connecting to it', async ({
		page
	}) => {
		await page.goto('/tests/dialog/?component=navbar&nopage=1&sidebar=current');
		await expect(dot(page)).toHaveAttribute('data-badge', 'healthy');
		await page.goto('/tests/dialog/?component=navbar&nopage=1&sidebar=pending');
		await expect(dot(page)).toHaveAttribute('data-badge', 'pending');

		const statusCalls = await page.evaluate(
			() =>
				(window as any).calls.filter((call: any) => call.cmd === 'get_server_sync_status').length
		);
		expect(statusCalls).toBe(0);
	});

	test('switching to a profile that never deployed clears an established badge', async ({
		page
	}) => {
		await page.goto('/tests/dialog/?component=navbar&nopage=1&sidebar=pending');
		await expect(dot(page)).toHaveAttribute('data-badge', 'pending');

		await page.evaluate(() => (window as any).switchProfile(2));
		await expect(dot(page)).toHaveCount(0);
	});

	test('a running local server wins over a pending remote', async ({ page }) => {
		await page.goto('/tests/dialog/?component=navbar&nopage=1&sidebar=pending&running=1');
		await expect(dot(page)).toHaveAttribute('data-badge', 'healthy');
	});
});
