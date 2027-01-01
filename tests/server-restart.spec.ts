import { expect, test } from '@playwright/test';

test('a deferred deployment can be acknowledged when its status refresh fails', async ({
	page
}) => {
	await page.goto('/tests/dialog/?status=pending');
	const remote = page.getByRole('tabpanel', { name: 'Remote server' });
	await expect(remote.getByText('Server update available. Preview the changes.')).toBeVisible();

	await page.evaluate(() => {
		const internals = (window as any).__TAURI_INTERNALS__;
		const invoke = internals.invoke;
		let deployed = false;

		internals.invoke = async (command: string, args: any, options: any) => {
			const response = await invoke(command, args, options);

			if (command === 'deploy_server_sync') {
				deployed = true;
				return {
					...response,
					restart: 'awaitingEmpty',
					state: {
						version: 1,
						operationSeq: 2,
						modsRevision: null,
						restartRequired: true,
						lastOperation: null
					}
				};
			}

			if (command === 'get_server_sync_status' && deployed) {
				return {
					...response,
					server: null,
					warnings: ['could not read server status: connection failed']
				};
			}

			return response;
		};
	});

	await remote.getByRole('button', { name: 'Preview', exact: true }).click();
	await remote.getByRole('button', { name: 'Deploy', exact: true }).click();
	await expect(remote.getByText(/^Not restarted/)).toBeVisible();

	const confirmRestart = remote.getByRole('button', { name: 'I confirmed the restart' });
	await expect(confirmRestart).toBeVisible();
	await confirmRestart.click();
	await expect(confirmRestart).toHaveCount(0);
	const acknowledgments = await page.evaluate(
		() =>
			(window as any).calls.filter(
				(call: any) => call.cmd === 'acknowledge_external_server_restart'
			).length
	);
	expect(acknowledgments).toBe(1);
});

test('a refresh started before deployment cannot erase the deployment restart state', async ({
	page
}) => {
	await page.goto('/tests/dialog/?status=pending&restart=1');
	const remote = page.getByRole('tabpanel', { name: 'Remote server' });
	const confirmRestart = remote.getByRole('button', { name: 'I confirmed the restart' });
	await expect(confirmRestart).toBeVisible();

	await page.evaluate(() => {
		const internals = (window as any).__TAURI_INTERNALS__;
		const invoke = internals.invoke;
		let holdNext = true;

		internals.invoke = async (command: string, args: any, options: any) => {
			const response = await invoke(command, args, options);

			if (command === 'get_server_sync_status' && holdNext) {
				holdNext = false;
				const server = { ...response.server, restartRequired: false };
				await new Promise<void>((resolve) => ((window as any).releaseOldStatus = resolve));
				return { ...response, server };
			}

			if (command === 'deploy_server_sync') {
				return {
					...response,
					restart: 'awaitingEmpty',
					state: {
						version: 1,
						operationSeq: 2,
						modsRevision: null,
						restartRequired: true,
						lastOperation: null
					}
				};
			}

			return response;
		};
	});

	await remote.getByRole('button', { name: 'Refresh', exact: true }).click();
	await page.waitForFunction(() => typeof (window as any).releaseOldStatus === 'function');
	await remote.getByRole('button', { name: 'Preview', exact: true }).click();
	await remote.getByRole('button', { name: 'Deploy', exact: true }).click();
	await expect(remote.getByText(/^Not restarted/)).toBeVisible();
	await page.evaluate(() => (window as any).releaseOldStatus());
	await expect(remote.getByRole('button', { name: 'Refresh', exact: true })).toBeEnabled();
	await expect(confirmRestart).toBeVisible();
	await confirmRestart.click();
	await expect(confirmRestart).toHaveCount(0);
	const acknowledgments = await page.evaluate(
		() =>
			(window as any).calls.filter(
				(call: any) => call.cmd === 'acknowledge_external_server_restart'
			).length
	);
	expect(acknowledgments).toBe(1);
});

test('Restart now refuses while someone is playing, then restarts and clears the reminder', async ({
	page
}) => {
	await page.goto('/tests/dialog/?status=pending&datHost=1&players=1');
	const remote = page.getByRole('tabpanel', { name: 'Remote server' });
	await remote.getByRole('button', { name: 'Preview', exact: true }).click();
	await remote.getByRole('button', { name: 'Deploy', exact: true }).click();
	await expect(remote.getByText(/^Not restarted/)).toBeVisible();

	const restart = remote.getByRole('button', { name: 'Restart now' });
	await restart.click();
	await expect
		.poll(() =>
			page.evaluate(
				() =>
					(window as any).calls.findLast((call: any) => call.cmd === 'plugin:dialog|message')?.args
						.message
			)
		)
		.toBe('1 player is on the server');
	await expect(restart).toBeEnabled();

	await page.evaluate(() => (window as any).setPlayers(0));
	await restart.click();
	await expect(restart).toHaveCount(0);
	await expect(remote.getByText(/^Not restarted/)).toHaveCount(0);
	await expect(remote.getByText('The server was restarted.')).toBeVisible();
});

test('Restart now is only offered when a hosting provider is set up', async ({ page }) => {
	await page.goto('/tests/dialog/?restart=1');
	const remote = page.getByRole('tabpanel', { name: 'Remote server' });
	await expect(remote.getByRole('button', { name: 'I confirmed the restart' })).toBeVisible();
	await expect(remote.getByRole('button', { name: 'Restart now' })).toHaveCount(0);
});
