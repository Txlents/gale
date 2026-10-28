import { expect, test } from '@playwright/test';

test('a deferred deployment can be acknowledged when its status refresh fails', async ({
	page
}) => {
	await page.goto('/tests/dialog/?mode=worker&status=upToDate&wpending=1');
	const remote = page.getByRole('tabpanel', { name: 'Remote server' });
	await expect(remote.getByText('Server update pending', { exact: true })).toBeVisible();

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

			if (command === 'get_server_sync_status' && deployed && args.request.refresh) {
				return {
					...response,
					server: null,
					worker: null,
					warnings: ['could not read server status: connection failed']
				};
			}

			return response;
		};
	});

	await remote.getByRole('button', { name: 'Preview', exact: true }).click();
	await remote.getByRole('button', { name: 'Deploy', exact: true }).click();
	await expect(remote.getByText('Restart deferred until the server is empty.')).toBeVisible();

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

test('a metadata poll cannot discard a live restart status after deployment', async ({ page }) => {
	await page.clock.install();
	await page.goto('/tests/dialog/?mode=worker&status=upToDate&wpending=1&restart=1');
	const remote = page.getByRole('tabpanel', { name: 'Remote server' });
	const confirmRestart = remote.getByRole('button', { name: 'I confirmed the restart' });
	await expect(confirmRestart).toBeVisible();

	await page.evaluate(() => {
		const internals = (window as any).__TAURI_INTERNALS__;
		const invoke = internals.invoke;
		let deployed = false;
		let held = false;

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

			if (command !== 'get_server_sync_status' || !deployed) return response;

			if (!args.request.refresh) {
				return { ...response, server: null, worker: { ...response.worker, server: null } };
			}

			const server = { ...response.server, restartRequired: false };

			if (!held) {
				held = true;
				await new Promise<void>((resolve) => ((window as any).releaseRestartStatus = resolve));
			}

			return { ...response, server, worker: { ...response.worker, server } };
		};
	});

	await page.clock.runFor(59_000);
	await remote.getByRole('button', { name: 'Preview', exact: true }).click();
	await remote.getByRole('button', { name: 'Deploy', exact: true }).click();
	await expect(remote.getByText('Restart deferred until the server is empty.')).toBeVisible();
	await page.waitForFunction(() => typeof (window as any).releaseRestartStatus === 'function');
	await page.clock.runFor(2_500);
	await page.evaluate(() => (window as any).releaseRestartStatus());
	await expect(confirmRestart).toHaveCount(0);
});

test('a refresh started before deployment cannot erase the deployment restart state', async ({
	page
}) => {
	await page.goto('/tests/dialog/?mode=worker&status=upToDate&wpending=1&restart=1');
	const remote = page.getByRole('tabpanel', { name: 'Remote server' });
	const confirmRestart = remote.getByRole('button', { name: 'I confirmed the restart' });
	await expect(confirmRestart).toBeVisible();

	await page.evaluate(() => {
		const internals = (window as any).__TAURI_INTERNALS__;
		const invoke = internals.invoke;
		let holdNext = true;

		internals.invoke = async (command: string, args: any, options: any) => {
			const response = await invoke(command, args, options);

			if (command === 'get_server_sync_status' && args.request.refresh && holdNext) {
				holdNext = false;
				const server = { ...response.server, restartRequired: false };
				await new Promise<void>((resolve) => ((window as any).releaseOldStatus = resolve));
				return { ...response, server, worker: { ...response.worker, server } };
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
	await expect(remote.getByText('Restart deferred until the server is empty.')).toBeVisible();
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
