import { test, expect, type Page } from '@playwright/test';

const lastSave = (page: Page) =>
	page.evaluate(
		() =>
			(window as any).calls
				.filter((call: any) => call.cmd === 'set_dedicated_server_settings')
				.at(-1).args.request
	);

const statusCallCount = (page: Page) =>
	page.evaluate(
		() => (window as any).calls.filter((call: any) => call.cmd === 'get_server_sync_status').length
	);

test('local settings save includes the password and its remember choice', async ({ page }) => {
	await page.goto('/tests/dialog/?local=1');

	const localTab = page.getByRole('tabpanel', { name: 'This computer' });
	await localTab.getByLabel('Server name').fill('Friends server');
	await localTab.getByLabel('World').fill('Friends');
	await localTab.getByLabel('Password', { exact: true }).fill('test-game-password');
	await localTab.getByLabel('Server port').fill('2458');
	await page.getByRole('button', { name: 'Save settings' }).waitFor({ state: 'visible' });
	await page.getByRole('button', { name: 'Save settings' }).click();
	await expect(localTab.getByRole('button', { name: 'Launch server' })).toBeEnabled();
	const first = await lastSave(page);
	expect(first).toMatchObject({
		gamePassword: 'test-game-password',
		rememberGamePassword: true
	});
	expect(first.settings.serverName).toBe('Friends server');
	expect(first.settings.world).toBe('Friends');

	await localTab.getByLabel('Remember password').uncheck();
	await expect(localTab.getByText('With Remember password off,')).toBeVisible();
	await localTab.getByLabel('Password', { exact: true }).fill('test-game-password');
	await page.getByRole('button', { name: 'Save settings' }).click();
	await expect(localTab.getByText('With Remember password off,')).toBeVisible();
	const second = await lastSave(page);
	expect(second).toMatchObject({
		gamePassword: 'test-game-password',
		rememberGamePassword: false,
		rememberRemotePassword: true,
		rememberDatHostPassword: true
	});
});

test('an unverifiable certificate is pinned only after its fingerprint is accepted', async ({
	page
}) => {
	const fingerprint = 'AB:CD:EF:01:23:45:67:89';
	await page.goto(`/tests/dialog/?certificate=${encodeURIComponent(fingerprint)}`);
	const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
	await remoteTab.getByLabel('Protocol').click();
	await page.getByRole('option', { name: 'FTPS (TLS required)' }).click();
	await remoteTab.getByLabel('Password', { exact: true }).fill('test-remote-password');

	const pinsSent = () =>
		page.evaluate(() =>
			(window as any).calls
				.filter((call: any) => call.cmd === 'test_remote_server_connection')
				.map((call: any) => call.args.request.settings.transport.trustedCertificate)
		);
	const dialogs = () =>
		page.evaluate(() =>
			(window as any).calls
				.filter((call: any) => call.cmd === 'plugin:dialog|message')
				.map((call: any) => call.args)
		);
	const testConnection = async () => {
		await remoteTab.getByRole('button', { name: 'Test connection' }).click();
		await expect(remoteTab.getByRole('button', { name: 'Test connection' })).toBeEnabled();
	};

	await page.evaluate(() => (window as any).answerDialogs('Cancel'));
	await testConnection();
	const [prompt] = await dialogs();
	expect(prompt.title).toBe('Certificate cannot be verified');
	expect(prompt.message).toContain(fingerprint);
	expect(prompt.message).toContain('example.test');
	expect(await pinsSent()).toEqual([null]);

	await page.evaluate(() => (window as any).answerDialogs('Ok'));
	await testConnection();
	// The declined attempt pinned nothing; the accepted one retries with the pin.
	expect(await pinsSent()).toEqual([null, null, fingerprint]);
	expect((await dialogs()).at(-1)).toMatchObject({
		title: 'Connection successful',
		message:
			'Connected to example.test with encryption. Certificate verification is bypassed for this host.'
	});

	await page.getByRole('button', { name: 'Save settings' }).click();
	await expect
		.poll(async () => (await lastSave(page))?.settings.remote.transport)
		.toMatchObject({
			protocol: 'ftps',
			trustedCertificate: fingerprint
		});
});

test('connection tests run against unsaved input and Discard restores the loaded values', async ({
	page
}) => {
	await page.goto('/tests/dialog/?unset=1');
	await page.getByRole('tab', { name: 'Remote server' }).click();
	const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
	await remoteTab.getByLabel('Host', { exact: true }).fill('example.test');
	await remoteTab.getByLabel('Username').fill('test-user');
	await remoteTab.getByLabel('Password', { exact: true }).fill('test-remote-password');
	await remoteTab.getByRole('button', { name: 'Test connection' }).click();
	await expect(remoteTab.getByRole('button', { name: 'Test connection' })).toBeEnabled();
	const connectionTest = await page.evaluate(
		() =>
			(window as any).calls.find((call: any) => call.cmd === 'test_remote_server_connection').args
				.request
	);
	expect(connectionTest.settings.transport.host).toBe('example.test');
	expect(connectionTest.password).toBe('test-remote-password');
	expect(
		await page.evaluate(() =>
			(window as any).calls.some((call: any) => call.cmd === 'set_dedicated_server_settings')
		)
	).toBe(false);

	// The loaded snapshot is the local defaults: Discard snaps the tab back.
	await page.getByRole('button', { name: 'Discard' }).click();
	await page.getByRole('tab', { name: 'Remote server' }).click();
	await expect(remoteTab.getByLabel('Host', { exact: true })).toHaveValue('');
});

test('switching tabs does not mark the form dirty', async ({ page }) => {
	await page.goto('/tests/dialog/?local=1&status=upToDate');
	await expect(page.getByText('Unsaved changes')).toHaveCount(0);
	await page.getByRole('tab', { name: 'Remote server' }).click();
	await expect(page.getByText('Server is up to date')).toBeVisible();
	await expect(page.getByText('Unsaved changes')).toHaveCount(0);
	await page.getByRole('tab', { name: 'This computer' }).click();
	await expect(page.getByText('Unsaved changes')).toHaveCount(0);
});

test('an unconfigured remote shows setup guidance and never polls status', async ({ page }) => {
	await page.clock.install();
	await page.goto('/tests/dialog/?unset=1');
	await page.getByRole('tab', { name: 'Remote server' }).click();
	const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
	await expect(remoteTab.getByText('Not set up yet')).toBeVisible();
	await expect(
		remoteTab.getByText('Enter the connection details below and save to start deploying.')
	).toBeVisible();
	await page.clock.runFor(60_500);
	expect(await statusCallCount(page)).toBe(0);
});

test('deploy stays disabled while settings are dirty', async ({ page }) => {
	await page.goto('/tests/dialog/?status=upToDate');
	const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
	await expect(remoteTab.getByText('Server is up to date')).toBeVisible();
	await remoteTab.getByLabel('Host', { exact: true }).fill('changed.example.test');
	await expect(remoteTab.getByText('Save or discard your changes before deploying.')).toBeVisible();
	await expect(remoteTab.getByRole('button', { name: 'Preview' })).toBeDisabled();
});

test('toggling a Remember checkbox is a change: dirty, restorable, and saved', async ({ page }) => {
	await page.goto('/tests/dialog/?status=upToDate');
	const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
	const remember = remoteTab.getByLabel('Remember password');
	await expect(remember).toBeChecked();

	await remember.uncheck();
	await expect(page.getByText('Unsaved changes')).toBeVisible();

	// Discard restores the checkbox and keeps the current tab.
	await page.getByRole('button', { name: 'Discard' }).click();
	await expect(remember).toBeChecked();
	await expect(page.getByText('Unsaved changes')).toHaveCount(0);
	await expect(remoteTab.getByText('Server is up to date')).toBeVisible();

	await remember.uncheck();
	await page.getByRole('button', { name: 'Save settings' }).click();
	const save = await lastSave(page);
	expect(save.rememberRemotePassword).toBe(false);
	await expect(page.getByText('Unsaved changes')).toHaveCount(0);
});

test.describe('saved credentials', () => {
	test('stored remote password shows dots and stays stored when untouched', async ({ page }) => {
		await page.goto('/tests/dialog/?saved=1');
		const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
		const password = remoteTab.getByLabel('Password', { exact: true });
		await expect(password).toHaveAttribute('placeholder', '••••••••');

		await remoteTab.getByLabel('Username').fill('other-user');
		await page.getByRole('button', { name: 'Save settings' }).click();
		const save = await lastSave(page);
		// Empty values with enabled flags preserve stored credentials.
		expect(save).toMatchObject({
			remotePassword: '',
			rememberRemotePassword: true,
			datHostPassword: '',
			rememberDatHostPassword: true,
			gamePassword: '',
			rememberGamePassword: true
		});
		await expect(password).toHaveAttribute('placeholder', '••••••••');
	});

	test('a typed credential replaces the saved one and returns to dots after saving', async ({
		page
	}) => {
		await page.goto('/tests/dialog/?saved=1');
		const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
		const password = remoteTab.getByLabel('Password', { exact: true });
		await password.fill('new-secret');
		await page.getByRole('button', { name: 'Save settings' }).click();
		const save = await lastSave(page);
		expect(save.remotePassword).toBe('new-secret');
		await expect(password).toHaveAttribute('placeholder', '••••••••');
	});
});

test.describe('per-credential remember controls', () => {
	test('the remote password flag clears only itself', async ({ page }) => {
		await page.goto('/tests/dialog/?saved=1');
		const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
		await remoteTab.getByLabel('Remember password').uncheck();
		await expect(page.getByText('Unsaved changes')).toBeVisible();
		await page.getByRole('button', { name: 'Save settings' }).click();
		expect(await lastSave(page)).toMatchObject({
			remotePassword: '',
			rememberRemotePassword: false,
			datHostPassword: '',
			rememberDatHostPassword: true,
			gamePassword: '',
			rememberGamePassword: true
		});
	});

	test('the DatHost password flag clears only itself', async ({ page }) => {
		await page.goto('/tests/dialog/?saved=1');
		const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
		await remoteTab.getByLabel('Hosting provider').click();
		await page.getByRole('option', { name: 'DatHost' }).click();
		// Two "Remember password" boxes exist now. The DatHost one is second.
		await remoteTab.getByLabel('Remember password').nth(1).uncheck();
		await page.getByRole('button', { name: 'Save settings' }).click();
		expect(await lastSave(page)).toMatchObject({
			datHostPassword: '',
			rememberDatHostPassword: false,
			remotePassword: '',
			rememberRemotePassword: true,
			gamePassword: '',
			rememberGamePassword: true
		});
	});

	test('discard restores the checkboxes and clears typed secrets', async ({ page }) => {
		await page.goto('/tests/dialog/?saved=1');
		const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
		const password = remoteTab.getByLabel('Password', { exact: true });
		await remoteTab.getByLabel('Remember password').uncheck();
		await password.fill('typed-secret');
		await page.getByRole('button', { name: 'Discard' }).click();
		await expect(remoteTab.getByLabel('Remember password')).toBeChecked();
		await expect(password).toHaveValue('');
		await expect(password).toHaveAttribute('placeholder', '••••••••');
	});
});

test('an open page never re-reads the server on its own', async ({ page }) => {
	await page.clock.install();
	await page.goto('/tests/dialog/?status=upToDate');
	const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
	await expect(remoteTab.getByText('Server is up to date')).toBeVisible();
	await page.clock.runFor(10 * 60_000);
	expect(await statusCallCount(page)).toBe(1);
});

test('a failed manual refresh surfaces an error toast', async ({ page }) => {
	await page.goto('/tests/dialog/?status=upToDate');
	const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
	await expect(remoteTab.getByText('Server is up to date')).toBeVisible();
	await page.evaluate(() => (window as any).fail('get_server_sync_status'));
	await remoteTab.getByRole('button', { name: 'Refresh' }).click();
	await expect(page.getByText(/Failed to get server sync status/).first()).toBeVisible();
});

for (const cancelStop of [false, true]) {
	test(`force-stop ${cancelStop ? 'honors' : 'confirms'} the cancel dialog`, async ({ page }) => {
		await page.goto(`/tests/dialog/?local=1&running=1${cancelStop ? '&cancelStop=1' : ''}`);
		const localTab = page.getByRole('tabpanel', { name: 'This computer' });
		await expect(localTab.getByRole('button', { name: 'Launch server' })).toBeDisabled();
		await localTab.getByRole('button', { name: 'Force stop server' }).click();
		const messageCall = () =>
			page.evaluate(() =>
				(window as any).calls.find((call: any) => call.cmd === 'plugin:dialog|message')
			);
		await expect.poll(messageCall).toBeTruthy();
		expect((await messageCall()).args.message).toContain('Unsaved world progress may be lost');
		if (cancelStop) {
			await expect(localTab.getByRole('button', { name: 'Launch server' })).toBeDisabled();
		} else {
			// The status card clears once the stopped status lands.
			await expect(localTab.getByRole('button', { name: 'Force stop server' })).toHaveCount(0);
			await expect(localTab.getByRole('button', { name: 'Launch server' })).toBeEnabled();
		}
		const stopped = await page.evaluate(() =>
			(window as any).calls.some((call: any) => call.cmd === 'force_stop_dedicated_server')
		);
		expect(stopped).toBe(!cancelStop);
	});
}

test('a failed live refresh reports unavailable instead of spinning forever', async ({ page }) => {
	await page.goto('/tests/dialog/?status=upToDate&failStatus=1');
	const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
	await expect(remoteTab.getByText("Couldn't check the server")).toBeVisible();
	await expect(remoteTab.getByText('Checking server')).toHaveCount(0);
});

test('an unpublished profile explains the blocker and disables deployment', async ({ page }) => {
	await page.goto('/tests/dialog/?nopub=1');
	const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
	await expect(
		remoteTab.getByText(
			"This profile hasn't been published yet. Publish it from the toolbar before deploying."
		)
	).toBeVisible();
	await expect(remoteTab.getByRole('button', { name: 'Preview' })).toBeDisabled();
	await remoteTab.getByText('Server config files').click();
	await expect(remoteTab.getByRole('button', { name: 'Preview config changes' })).toBeDisabled();
});

test('switching profiles resets the remote status instead of leaking it', async ({ page }) => {
	await page.goto('/tests/dialog/?status=upToDate');
	const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
	await expect(remoteTab.getByText('Server is up to date')).toBeVisible();

	await page.evaluate(() => (window as any).switchProfile(2));
	await expect(remoteTab.getByText('Server has never been deployed')).toBeVisible();
	await expect(remoteTab.getByText('Server is up to date')).toHaveCount(0);
	// The new profile was queried fresh rather than reusing cached state.
	const afterSwitch = await page.evaluate(
		() => (window as any).calls.filter((call: any) => call.cmd === 'get_server_sync_status').length
	);
	expect(afterSwitch).toBeGreaterThan(0);
});

test('a delayed settings response cannot replace the newly selected profile', async ({ page }) => {
	await page.goto('/tests/dialog/?holdInitialSettings=1');
	await expect
		.poll(() =>
			page.evaluate(
				() =>
					(window as any).calls.filter((call: any) => call.cmd === 'get_dedicated_server_settings')
						.length
			)
		)
		.toBeGreaterThan(0);

	await page.evaluate(() => (window as any).switchProfile(2));
	const host = page
		.getByRole('tabpanel', { name: 'Remote server' })
		.getByLabel('Host', { exact: true });
	await expect(host).toHaveValue('second.example.test');
	await page.evaluate(async () => {
		(window as any).releaseInitialSettings();
		await new Promise((resolve) => setTimeout(resolve, 0));
	});
	await expect(host).toHaveValue('second.example.test');
});

test('freshness compares publication times, not their text', async ({ page }) => {
	await page.goto('/tests/dialog/?status=upToDate');
	const remote = page.getByRole('tabpanel', { name: 'Remote server' });
	await expect(remote.getByText('Server is up to date')).toBeVisible();
	const refresh = async (revision: string) => {
		const before = await statusCallCount(page);
		await page.evaluate((revision) => (window as any).setPublicationRevision(revision), revision);
		await remote.getByRole('button', { name: 'Refresh' }).click();
		await expect.poll(() => statusCallCount(page)).toBeGreaterThan(before);
	};

	// The deployed publication, written with an offset instead of Z.
	await refresh('2026-09-22T02:00:00+02:00');
	await expect(remote.getByText('Server is up to date')).toBeVisible();

	// Half a second newer than the deployed publication.
	await refresh('2026-09-22T00:00:00.500Z');
	await expect(remote.getByText('Server update available. Preview the changes.')).toBeVisible();
});

test('a profile switch keeps no form choices or late results of the previous profile', async ({
	page
}) => {
	await page.goto('/tests/dialog/?status=upToDate&saved=1');
	const remote = page.getByRole('tabpanel', { name: 'Remote server' });
	const host = remote.getByLabel('Host', { exact: true });
	const remember = remote.getByLabel('Remember password');
	await remember.uncheck();
	await page.evaluate(() => (window as any).hold('set_dedicated_server_settings'));
	await page.getByRole('button', { name: 'Save settings' }).click();

	await page.evaluate(() => (window as any).switchProfile(2));
	await expect(host).toHaveValue('second.example.test');
	await page.evaluate(() => (window as any).release());
	await expect(page.getByText('Server settings saved')).toBeVisible();
	await expect(host).toHaveValue('second.example.test');
	await expect(remember).toBeChecked();
});
