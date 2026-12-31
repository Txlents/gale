import { expect, test } from '@playwright/test';

test('a late answer cannot replace a newer status', async ({ page }) => {
	await page.goto('/tests/dialog/?status=pending');
	const remote = page.getByRole('tabpanel', { name: 'Remote server' });
	await expect(remote.getByText('Server update available. Preview the changes.')).toBeVisible();

	await page.evaluate(() => {
		const internals = (window as any).__TAURI_INTERNALS__;
		const invoke = internals.invoke;
		let deployed = false;
		let held = false;

		internals.invoke = async (command: string, args: any, options: any) => {
			const response = await invoke(command, args, options);

			if (command === 'deploy_server_sync') deployed = true;
			if (command === 'get_server_sync_status' && deployed && !held) {
				held = true;
				await new Promise<void>((resolve) => ((window as any).releaseSupersededStatus = resolve));
				(window as any).supersededStatusAnswered = true;
			}

			return response;
		};
	});

	await remote.getByRole('button', { name: 'Preview', exact: true }).click();
	await remote.getByRole('button', { name: 'Deploy', exact: true }).click();
	await page.waitForFunction(() => typeof (window as any).releaseSupersededStatus === 'function');
	await remote.getByRole('button', { name: 'Refresh', exact: true }).click();
	await expect(remote.getByText('Server is up to date')).toBeVisible();

	await page.evaluate(() => (window as any).setPublicationRevision('2026-09-23T00:00:00Z'));
	await remote.getByRole('button', { name: 'Refresh', exact: true }).click();
	await expect(remote.getByText('Server update available. Preview the changes.')).toBeVisible();

	await page.evaluate(() => (window as any).releaseSupersededStatus());
	await page.waitForFunction(() => (window as any).supersededStatusAnswered);
	await expect(remote.getByText('Server update available. Preview the changes.')).toBeVisible();
	await expect(remote.getByText('Server is up to date')).toHaveCount(0);
});

test('a failed deployment shows what the server is left with', async ({ page }) => {
	await page.goto('/tests/dialog/?status=pending');
	const remote = page.getByRole('tabpanel', { name: 'Remote server' });
	await remote.getByRole('button', { name: 'Preview', exact: true }).click();
	await page.evaluate(() => {
		(window as any).fail('deploy_server_sync');
		(window as any).leaveDeploymentIncomplete();
	});
	await remote.getByRole('button', { name: 'Deploy', exact: true }).click();
	await expect(remote.getByText('The last deployment did not finish.')).toBeVisible();
	await expect(remote.getByRole('button', { name: 'I confirmed the restart' })).toBeVisible();
});
