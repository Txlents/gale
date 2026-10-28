import { expect, test } from '@playwright/test';

test('a superseded live refresh does not block later metadata updates', async ({ page }) => {
	await page.clock.install();
	await page.goto('/tests/dialog/?mode=worker&status=upToDate&wpending=1');
	const remote = page.getByRole('tabpanel', { name: 'Remote server' });
	await expect(remote.getByText('Server update pending', { exact: true })).toBeVisible();

	await page.evaluate(() => {
		const internals = (window as any).__TAURI_INTERNALS__;
		const invoke = internals.invoke;
		let deployed = false;
		let held = false;

		internals.invoke = async (command: string, args: any, options: any) => {
			const response = await invoke(command, args, options);

			if (command === 'deploy_server_sync') deployed = true;
			if (command === 'get_server_sync_status' && deployed && args.request.refresh && !held) {
				held = true;
				await new Promise<void>((resolve) => ((window as any).releaseSupersededStatus = resolve));
			}

			return response;
		};
	});

	await remote.getByRole('button', { name: 'Preview', exact: true }).click();
	await remote.getByRole('button', { name: 'Deploy', exact: true }).click();
	await page.waitForFunction(() => typeof (window as any).releaseSupersededStatus === 'function');
	await remote.getByRole('button', { name: 'Refresh', exact: true }).click();
	await expect(remote.getByText('Server is up to date')).toBeVisible();

	await page.evaluate(() => (window as any).setWorkerPending('2026-09-23T12:00:00Z'));
	await page.clock.runFor(60_500);
	await expect(remote.getByText('Server update pending', { exact: true })).toBeVisible();
	await page.evaluate(() => (window as any).releaseSupersededStatus());
});
