import { test, expect, type Page } from '@playwright/test';

for (const [scenario, expected] of [
	['', 'Deleted from server'],
	['&many=1', 'Modified on server']
] as const) {
	test(`server config review describes the remote copy: ${expected}`, async ({ page }) => {
		await page.goto(`/tests/dialog/?status=upToDate${scenario}`);
		const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
		await remoteTab.getByText('Server config files', { exact: true }).click();
		await remoteTab.getByRole('button', { name: 'Preview config changes' }).click();
		await expect(page.getByTestId('server-config-row').first().getByText(expected)).toBeVisible();
	});
}

test('the primary sync flow deploys mods only', async ({ page }) => {
	await page.goto('/tests/dialog/');
	const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
	await remoteTab.getByRole('button', { name: 'Preview', exact: true }).click();
	await expect(remoteTab.getByRole('button', { name: 'Deploy', exact: true })).toBeEnabled();
	await expect(page.getByTestId('server-config-row')).toHaveCount(0);
	const modsSelection = await page.evaluate(
		() =>
			(window as any).calls.filter((call: any) => call.cmd === 'preview_server_sync').at(-1).args
				.request.selection
	);
	expect(modsSelection).toEqual({
		includeMods: true,
		includeConfigs: false,
		applyConfigs: [],
		restoreConfigs: [],
		declineConfigs: []
	});
	await remoteTab.getByRole('button', { name: 'Deploy', exact: true }).click();
	await expect(page.getByText('Mod deployment finished.')).toBeVisible();
	// Config deployment stays available as a separate explicit action.
	await remoteTab.getByText('Server config files', { exact: true }).click();
	await remoteTab.getByRole('button', { name: 'Preview config changes', exact: true }).click();
	await expect(page.getByTestId('server-config-row')).toHaveCount(1);
	const configSelection = await page.evaluate(
		() =>
			(window as any).calls.filter((call: any) => call.cmd === 'preview_server_sync').at(-1).args
				.request.selection
	);
	expect(configSelection).toMatchObject({ includeMods: false, includeConfigs: true });
	await expect(remoteTab.getByRole('button', { name: 'Push configs', exact: true })).toBeEnabled();
});

test('a zero-change preview says so explicitly and keeps Deploy', async ({ page }) => {
	await page.goto(`/tests/dialog/?unchanged=166&unmanaged=2`);
	const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
	await remoteTab.getByRole('button', { name: 'Preview', exact: true }).click();
	await expect(
		page.getByText('No mod file changes found. The server already matches the published mod files.')
	).toBeVisible();
	// The generic review instruction must not imply changes to inspect.
	await expect(page.getByText('Review the changes, then deploy.')).toHaveCount(0);
	await expect(
		page.getByText('Deploying records this publication as deployed without changing any files.')
	).toBeVisible();
	// Unmanaged files are reported separately; they are not changes.
	await expect(
		page.getByText('2 unmanaged file(s) on the server were left untouched.')
	).toBeVisible();
	// Deploy stays available: a zero-diff deploy still records the
	// publication's mod revision as deployed on the server.
	await expect(remoteTab.getByRole('button', { name: 'Deploy', exact: true })).toBeEnabled();
});

test('restart preference survives reload and stays profile-specific', async ({ page }) => {
	await page.goto(`/tests/dialog/?profile=first`);
	const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
	await remoteTab.getByLabel('Restart after deploy', { exact: true }).click();
	await page.getByRole('option', { name: 'When the server is empty', exact: true }).click();
	await page.reload();
	await expect(remoteTab.getByLabel('Restart after deploy', { exact: true })).toHaveText(
		'When the server is empty'
	);
	await page.goto(`/tests/dialog/?profile=second`);
	await expect(
		page.getByRole('tabpanel', { name: 'Remote server' }).getByLabel('Restart after deploy', {
			exact: true
		})
	).toHaveText('Never');
	await page.goto(`/tests/dialog/?profile=first`);
	await expect(
		page.getByRole('tabpanel', { name: 'Remote server' }).getByLabel('Restart after deploy', {
			exact: true
		})
	).toHaveText('When the server is empty');
});

test('config review retains decisions across filtering and invalidates approval', async ({
	page
}) => {
	await page.goto(`/tests/dialog/?many=1`);
	const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
	await remoteTab.getByRole('button', { name: 'Refresh', exact: true }).waitFor();
	await remoteTab.getByText('Server config files', { exact: true }).click();
	await remoteTab.getByRole('button', { name: 'Preview config changes', exact: true }).click();
	const rows = page.getByTestId('server-config-row');
	await expect(rows).toHaveCount(12);
	await expect(rows.first()).toHaveAttribute('data-path', 'BepInEx/config/file-003.cfg');
	await expect(page.getByText('3 files still need a decision')).toBeVisible();
	await remoteTab.getByRole('button', { name: 'Show files needing review' }).click();
	await expect(rows).toHaveCount(3);
	await rows.first().getByRole('button', { name: 'Apply' }).click();
	await expect(page.getByText('2 files still need a decision')).toBeVisible();
	await expect(remoteTab.getByRole('button', { name: 'Push configs', exact: true })).toBeDisabled();
	await remoteTab.getByRole('button', { name: 'Preview config changes', exact: true }).click();
	await expect(remoteTab.getByRole('button', { name: 'Push configs', exact: true })).toBeEnabled();
	await remoteTab.getByRole('button', { name: 'Show all config files' }).click();
	await expect(rows).toHaveCount(12);
	await expect(remoteTab.getByRole('button', { name: 'Push configs', exact: true })).toBeEnabled();
	await expect(rows.filter({ hasText: 'file-000.cfg' })).toBeVisible();
	const selected = await page.evaluate(
		() =>
			(window as any).calls.filter((call: any) => call.cmd === 'preview_server_sync').at(-1).args
				.request.selection
	);
	expect(selected).toMatchObject({
		includeMods: false,
		includeConfigs: true,
		applyConfigs: ['BepInEx/config/file-003.cfg']
	});
});

test('explicit restart confirmation clears the reminder', async ({ page }) => {
	await page.goto(`/tests/dialog/?restart=1`);
	const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
	await remoteTab.getByRole('button', { name: 'Preview', exact: true }).click();
	await expect(remoteTab.getByRole('button', { name: 'Deploy', exact: true })).toBeEnabled();
	await remoteTab.getByRole('button', { name: 'I confirmed the restart' }).click();
	await expect(remoteTab.getByRole('button', { name: 'I confirmed the restart' })).toHaveCount(0);
	await expect(remoteTab.getByRole('button', { name: 'Deploy', exact: true })).toBeDisabled();
	const calls = await page.evaluate(() => (window as any).calls);
	expect(calls.some((call: any) => call.cmd === 'plugin:dialog|message')).toBe(true);
	expect(calls.some((call: any) => call.cmd === 'acknowledge_external_server_restart')).toBe(true);
});

test('saved future policies stick, failed saves revert', async ({ page }) => {
	await page.goto(`/tests/dialog/?many=1`);
	const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
	await remoteTab.getByText('Server config files', { exact: true }).click();
	await remoteTab.getByRole('button', { name: 'Preview config changes', exact: true }).click();
	const rows = page.getByTestId('server-config-row');
	await expect(rows).toHaveCount(12);
	const policy = page.getByLabel('Future updates for BepInEx/config/file-000.cfg', {
		exact: true
	});
	await expect(policy).toHaveText('Ask each update');
	await policy.click();
	await page.getByRole('option', { name: 'Always apply updates', exact: true }).click();
	// The command returns nothing; the saved value is reflected locally.
	await expect(policy).toHaveText('Always apply updates');
	// A future policy is not a current Apply/Decline decision, but it
	// does invalidate the approved deployment inputs.
	await expect(page.getByText('3 files still need a decision')).toBeVisible();
	await expect(remoteTab.getByRole('button', { name: 'Push configs', exact: true })).toBeDisabled();
	// Filtering the row away and back must not resurrect the old policy.
	await remoteTab.getByRole('button', { name: 'Show files needing review' }).click();
	await expect(rows).toHaveCount(3);
	await remoteTab.getByRole('button', { name: 'Show all config files' }).click();
	await expect(rows).toHaveCount(12);
	await expect(policy).toHaveText('Always apply updates');
	// A failed write snaps back to the last saved policy and reports it.
	await page.evaluate(() => (window as any).fail('set_server_config_policy'));
	await policy.click();
	await page.getByRole('option', { name: 'Always keep my config', exact: true }).click();
	await expect(policy).toHaveText('Always apply updates');
	expect(
		await page.evaluate(
			() =>
				(window as any).calls.filter(
					(call: any) => call.cmd === 'plugin:dialog|message' && call.args.kind === 'error'
				).length
		)
	).toBe(1);
});

for (const operation of ['preview_server_sync', 'deploy_server_sync', 'set_server_config_policy']) {
	test(`${operation} blocks another config action until it settles`, async ({ page }) => {
		await page.goto('/tests/dialog/');
		const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
		await remoteTab.getByText('Server config files', { exact: true }).click();
		const preview = remoteTab.getByRole('button', { name: 'Preview config changes' });
		if (operation !== 'preview_server_sync') await preview.click();
		await page.evaluate((command) => (window as any).hold(command), operation);

		if (operation === 'preview_server_sync') {
			await preview.click();
		} else if (operation === 'deploy_server_sync') {
			await remoteTab.getByRole('button', { name: 'Restore BepInEx/config/test.cfg' }).click();
			await preview.click();
			await remoteTab.getByRole('button', { name: 'Push configs' }).click();
		} else {
			await page.getByLabel('Future updates for BepInEx/config/test.cfg').click();
			await page.getByRole('option', { name: 'Always apply updates' }).click();
		}

		await expect
			.poll(() =>
				page.evaluate(
					(command) => (window as any).calls.filter((call: any) => call.cmd === command).length,
					operation
				)
			)
			.toBe(1);
		await expect(preview).toBeDisabled();
		await expect(remoteTab.getByRole('button', { name: 'Refresh', exact: true })).toBeDisabled();
		await expect(remoteTab.getByLabel('Restart after deploy')).toBeDisabled();
		await page.evaluate(() => (window as any).release());
		await expect(preview).toBeEnabled();
	});
}

// `?mixed=1` seeds 16 config entries: 8 pending (5 modified on the
// server, 3 deleted from it) plus markApplied/write/unapplied/decline
// rows the bulk buttons must leave alone.
const mixedPending = Array.from(
	{ length: 8 },
	(_, index) => `BepInEx/config/mixed-${String(index).padStart(2, '0')}.cfg`
);
const mixedDeleted = mixedPending.slice(5);

function lastSelection(page: Page, cmd: string) {
	return page.evaluate(
		(command) =>
			(window as any).calls.filter((call: any) => call.cmd === command).at(-1).args.request
				.selection,
		cmd
	);
}

test('bulk decisions stage every pending config without a server call', async ({ page }) => {
	await page.goto('/tests/dialog/?mixed=1');
	const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
	await remoteTab.getByText('Server config files', { exact: true }).click();
	const preview = remoteTab.getByRole('button', { name: 'Preview config changes', exact: true });
	await preview.click();
	const rows = page.getByTestId('server-config-row');
	await expect(rows).toHaveCount(16);
	await expect(rows.filter({ hasText: 'Modified on server' })).toHaveCount(5);
	await expect(rows.filter({ hasText: 'Deleted from server' })).toHaveCount(3);
	await expect(page.getByText('8 files still need a decision')).toBeVisible();

	// Per-file picks the bulk buttons must overwrite; the 'unapplied'
	// row keeps its pick because bulk decisions only touch pending.
	await remoteTab
		.getByRole('button', { name: 'Decline BepInEx/config/mixed-00.cfg', exact: true })
		.click();
	await remoteTab
		.getByRole('button', { name: 'Restore BepInEx/config/mixed-05.cfg', exact: true })
		.click();
	await remoteTab
		.getByRole('button', { name: 'Apply BepInEx/config/mixed-11.cfg', exact: true })
		.click();
	await expect(page.getByText('6 files still need a decision')).toBeVisible();

	const callCounts = () =>
		page.evaluate(() => {
			const calls = (window as any).calls;
			const count = (cmd: string) => calls.filter((call: any) => call.cmd === cmd).length;
			return {
				preview: count('preview_server_sync'),
				deploy: count('deploy_server_sync'),
				policy: count('set_server_config_policy')
			};
		});

	const beforeApply = await callCounts();
	await remoteTab.getByRole('button', { name: 'Apply all', exact: true }).click();
	expect(await callCounts()).toEqual(beforeApply);
	await expect(page.getByText('0 files still need a decision')).toBeVisible();
	// The declined pending row was overwritten; the unapplied row's
	// individual Apply stands.
	await expect(rows.filter({ hasText: 'Will apply' })).toHaveCount(9);
	await expect(rows.filter({ hasText: 'Will decline' })).toHaveCount(0);

	await preview.click();
	let selected = await lastSelection(page, 'preview_server_sync');
	expect([...selected.applyConfigs].sort()).toEqual(
		[...mixedPending, 'BepInEx/config/mixed-11.cfg'].sort()
	);
	expect([...selected.restoreConfigs].sort()).toEqual([...mixedDeleted].sort());
	expect(selected.declineConfigs).toEqual([]);

	const beforeDecline = await callCounts();
	await remoteTab.getByRole('button', { name: 'Decline all', exact: true }).click();
	expect(await callCounts()).toEqual(beforeDecline);
	await expect(page.getByText('0 files still need a decision')).toBeVisible();
	await expect(rows.filter({ hasText: 'Will decline' })).toHaveCount(8);
	await expect(rows.filter({ hasText: 'Will apply' })).toHaveCount(1);

	await preview.click();
	selected = await lastSelection(page, 'preview_server_sync');
	expect([...selected.declineConfigs].sort()).toEqual([...mixedPending].sort());
	expect(selected.applyConfigs).toEqual(['BepInEx/config/mixed-11.cfg']);
	expect(selected.restoreConfigs).toEqual([]);

	await remoteTab.getByRole('button', { name: 'Push configs', exact: true }).click();
	await expect(page.getByText('Config synchronization finished.')).toBeVisible();
	const deployed = await lastSelection(page, 'deploy_server_sync');
	expect([...deployed.declineConfigs].sort()).toEqual([...mixedPending].sort());
	expect(deployed.applyConfigs).toEqual(['BepInEx/config/mixed-11.cfg']);
	expect(deployed.restoreConfigs).toEqual([]);
});

test('bulk decisions under the review filter still cover every pending entry', async ({ page }) => {
	await page.goto('/tests/dialog/?mixed=1');
	const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
	await remoteTab.getByText('Server config files', { exact: true }).click();
	const preview = remoteTab.getByRole('button', { name: 'Preview config changes', exact: true });
	await preview.click();
	const rows = page.getByTestId('server-config-row');
	await expect(rows).toHaveCount(16);
	await remoteTab.getByRole('button', { name: 'Show files needing review', exact: true }).click();
	await expect(rows).toHaveCount(8);

	await remoteTab.getByRole('button', { name: 'Apply all', exact: true }).click();
	await expect(page.getByText('0 files still need a decision')).toBeVisible();
	await remoteTab.getByRole('button', { name: 'Show all config files', exact: true }).click();
	await expect(rows).toHaveCount(16);
	await preview.click();
	let selected = await lastSelection(page, 'preview_server_sync');
	expect([...selected.applyConfigs].sort()).toEqual([...mixedPending].sort());
	expect([...selected.restoreConfigs].sort()).toEqual([...mixedDeleted].sort());
	expect(selected.declineConfigs).toEqual([]);
	// Non-pending rows were never staged.
	const applied = page.locator('[data-path="BepInEx/config/mixed-08.cfg"]');
	await expect(applied).toContainText('Up to date');
	await expect(applied).not.toContainText('Will');
	const declined = page.locator('[data-path="BepInEx/config/mixed-13.cfg"]');
	await expect(declined).toContainText('Declined');
	await expect(declined).not.toContainText('Will');

	await remoteTab.getByRole('button', { name: 'Show files needing review', exact: true }).click();
	await expect(rows).toHaveCount(8);
	await remoteTab.getByRole('button', { name: 'Decline all', exact: true }).click();
	await remoteTab.getByRole('button', { name: 'Show all config files', exact: true }).click();
	await preview.click();
	selected = await lastSelection(page, 'preview_server_sync');
	expect([...selected.declineConfigs].sort()).toEqual([...mixedPending].sort());
	expect(selected.applyConfigs).toEqual([]);
	expect(selected.restoreConfigs).toEqual([]);
});

test('bulk decisions preserve scroll position and focus', async ({ page }) => {
	await page.setViewportSize({ width: 1400, height: 650 });
	await page.goto('/tests/dialog/?mixed=1');
	const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
	await remoteTab.getByText('Server config files', { exact: true }).click();
	await remoteTab.getByRole('button', { name: 'Preview config changes', exact: true }).click();
	const rows = page.getByTestId('server-config-row');
	await expect(rows).toHaveCount(16);
	const applyAll = remoteTab.getByRole('button', { name: 'Apply all', exact: true });
	const declineAll = remoteTab.getByRole('button', { name: 'Decline all', exact: true });

	const inner = rows.first().locator('xpath=..');
	expect(await inner.evaluate((el) => el.scrollHeight > el.clientHeight)).toBe(true);
	const outerHandle = await inner.evaluateHandle((el) => {
		let node = el.parentElement;
		while (node) {
			const { overflowY } = getComputedStyle(node);
			if ((overflowY === 'auto' || overflowY === 'scroll') && node.scrollHeight > node.clientHeight)
				return node;
			node = node.parentElement;
		}
		return null;
	});
	const outer = outerHandle.asElement();
	expect(outer).not.toBeNull();

	const innerTop = await inner.evaluate((el) => {
		el.scrollTop = Math.floor((el.scrollHeight - el.clientHeight) / 2);
		return el.scrollTop;
	});
	expect(innerTop).toBeGreaterThan(0);
	const outerTop = await outer!.evaluate(
		(el, anchor) => {
			el.scrollTop += anchor.getBoundingClientRect().top - window.innerHeight / 2;
			return el.scrollTop;
		},
		await applyAll.elementHandle()
	);
	expect(outerTop).toBeGreaterThan(0);
	const windowY = await page.evaluate(() => window.scrollY);
	const settle = () =>
		page.evaluate(
			() =>
				new Promise<void>((resolve) =>
					requestAnimationFrame(() => requestAnimationFrame(() => resolve()))
				)
		);

	await applyAll.click();
	await expect(page.getByText('0 files still need a decision')).toBeVisible();
	await settle();
	expect(await inner.evaluate((el) => el.scrollTop)).toBe(innerTop);
	expect(await outer!.evaluate((el) => el.scrollTop)).toBe(outerTop);
	expect(await page.evaluate(() => window.scrollY)).toBe(windowY);
	await expect(applyAll).toBeFocused();
	await expect(rows).toHaveCount(16);

	await declineAll.click();
	await expect(rows.filter({ hasText: 'Will decline' })).toHaveCount(8);
	await settle();
	expect(await inner.evaluate((el) => el.scrollTop)).toBe(innerTop);
	expect(await outer!.evaluate((el) => el.scrollTop)).toBe(outerTop);
	expect(await page.evaluate(() => window.scrollY)).toBe(windowY);
	await expect(declineAll).toBeFocused();
	await expect(rows).toHaveCount(16);
});

const modsOnlySelection = {
	includeMods: true,
	includeConfigs: false,
	applyConfigs: [],
	restoreConfigs: [],
	declineConfigs: []
};
const decidedConfigSelection = {
	includeMods: false,
	includeConfigs: true,
	applyConfigs: ['BepInEx/config/test.cfg'],
	restoreConfigs: ['BepInEx/config/test.cfg'],
	declineConfigs: []
};

test('re-previewing config decisions stays config-only while mods are pending', async ({
	page
}) => {
	await page.goto('/tests/dialog/?status=pending');
	const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
	await expect(page.getByText('Server update available. Preview the changes.')).toBeVisible();

	await remoteTab.getByText('Server config files', { exact: true }).click();
	await remoteTab.getByRole('button', { name: 'Preview config changes', exact: true }).click();
	expect(await lastSelection(page, 'preview_server_sync')).toMatchObject({
		includeMods: false,
		includeConfigs: true
	});

	await remoteTab
		.getByRole('button', { name: 'Restore BepInEx/config/test.cfg', exact: true })
		.click();
	await expect(remoteTab.getByRole('button', { name: 'Push configs', exact: true })).toBeDisabled();

	// Inside the config workflow the shared button takes over: there is
	// no mods Preview or Deploy while it runs.
	await expect(remoteTab.getByRole('button', { name: 'Preview', exact: true })).toHaveCount(0);
	await expect(remoteTab.getByRole('button', { name: 'Deploy', exact: true })).toHaveCount(0);
	const repreview = remoteTab.getByRole('button', { name: 'Preview config changes', exact: true });
	await expect(repreview).toHaveCount(1);
	await repreview.click();

	expect(await lastSelection(page, 'preview_server_sync')).toEqual(decidedConfigSelection);
	const previews = await page.evaluate(() =>
		(window as any).calls.filter((call: any) => call.cmd === 'preview_server_sync')
	);
	expect(previews).toHaveLength(2);
	for (const call of previews) {
		expect(call.args.request.selection.includeMods).toBe(false);
	}

	await expect(remoteTab.getByRole('button', { name: 'Push configs', exact: true })).toBeEnabled();
	await expect(remoteTab.getByRole('button', { name: 'Deploy', exact: true })).toHaveCount(0);
	await remoteTab.getByRole('button', { name: 'Push configs', exact: true }).click();
	await expect(page.getByText('Config synchronization finished.')).toBeVisible();
	expect(await lastSelection(page, 'deploy_server_sync')).toEqual(decidedConfigSelection);

	const calls = await page.evaluate(() => (window as any).calls);
	for (const call of calls) {
		if (call.cmd === 'preview_server_sync' || call.cmd === 'deploy_server_sync') {
			expect(call.args.request.selection.includeMods).toBe(false);
		}
	}

	// A config-only push never discharges the owed mod payload.
	await remoteTab.getByRole('button', { name: 'Refresh', exact: true }).click();
	await expect(page.getByText('Server update available. Preview the changes.')).toBeVisible();
});

test('a mods preview and re-preview stay mods-only; deploying them re-reads the live status', async ({
	page
}) => {
	await page.goto('/tests/dialog/?status=pending');
	const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });

	await remoteTab.getByRole('button', { name: 'Preview', exact: true }).click();
	expect(await lastSelection(page, 'preview_server_sync')).toEqual(modsOnlySelection);

	await remoteTab.getByRole('button', { name: 'Preview', exact: true }).click();
	expect(await lastSelection(page, 'preview_server_sync')).toEqual(modsOnlySelection);
	expect(
		await page.evaluate(
			() => (window as any).calls.filter((call: any) => call.cmd === 'preview_server_sync').length
		)
	).toBe(2);
	await expect(remoteTab.getByRole('button', { name: 'Deploy', exact: true })).toBeEnabled();

	await expect(remoteTab.getByRole('button', { name: 'Push configs', exact: true })).toHaveCount(0);
	await remoteTab.getByText('Server config files', { exact: true }).click();
	await expect(
		remoteTab.getByRole('button', { name: 'Preview config changes', exact: true })
	).toBeVisible();

	const liveReads = () =>
		page.evaluate(
			() =>
				(window as any).calls.filter((call: any) => call.cmd === 'get_server_sync_status').length
		);
	const readsBefore = await liveReads();
	await remoteTab.getByRole('button', { name: 'Deploy', exact: true }).click();
	await expect(page.getByText('Mod deployment finished.')).toBeVisible();
	expect(await lastSelection(page, 'deploy_server_sync')).toEqual(modsOnlySelection);

	// The page re-reads the server on its own and shows what came back
	// instead of assuming the outcome.
	await expect.poll(liveReads).toBeGreaterThan(readsBefore);
	await expect(page.getByText('Server update available. Preview the changes.')).toHaveCount(0);
});

test('leaving the config workflow returns the shared preview to mods', async ({ page }) => {
	await page.goto('/tests/dialog/');
	const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
	await remoteTab.getByText('Server config files', { exact: true }).click();
	await remoteTab.getByRole('button', { name: 'Preview config changes', exact: true }).click();
	await remoteTab
		.getByRole('button', { name: 'Restore BepInEx/config/test.cfg', exact: true })
		.click();

	const callCounts = () =>
		page.evaluate(() => {
			const calls = (window as any).calls;
			const count = (cmd: string) => calls.filter((call: any) => call.cmd === cmd).length;
			return { preview: count('preview_server_sync'), deploy: count('deploy_server_sync') };
		});
	const before = await callCounts();

	await remoteTab.getByRole('button', { name: 'Back to mod deployment', exact: true }).click();
	expect(await callCounts()).toEqual(before);
	await expect(page.getByTestId('server-config-row')).toHaveCount(0);
	const sharedPreview = remoteTab.getByRole('button', { name: 'Preview', exact: true });
	await expect(sharedPreview).toHaveCount(1);

	await sharedPreview.click();
	expect(await lastSelection(page, 'preview_server_sync')).toEqual(modsOnlySelection);
});

test('choosing to deploy a client-only mod needs a new preview', async ({ page }) => {
	await page.goto('/tests/dialog/?status=pending&clientMods=1');
	const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
	const preview = remoteTab.getByRole('button', { name: 'Preview', exact: true });
	const deploy = remoteTab.getByRole('button', { name: 'Deploy', exact: true });
	await preview.click();
	await remoteTab.getByText('Client-only mods (1 of 3 skipped)').click();
	await expect(remoteTab.getByText('Needed by A-Content')).toBeVisible();
	await expect(remoteTab.getByRole('button', { name: /A-Library/ })).toHaveCount(0);
	await expect(deploy).toBeEnabled();

	await remoteTab.getByRole('button', { name: 'Deploy anyway A-Hud' }).click();
	await expect(deploy).toBeDisabled();
	await expect(remoteTab.getByText('Client-only mods (0 of 3 skipped)')).toBeVisible();

	await preview.click();
	await expect(deploy).toBeEnabled();
	await remoteTab.getByRole('button', { name: "Don't deploy A-Camera" }).click();
	await expect(deploy).toBeDisabled();
	expect(
		await page.evaluate(() =>
			(window as any).calls
				.filter((call: any) => call.cmd === 'set_client_mod_deployment')
				.map((call: any) => call.args)
		)
	).toEqual([
		{ name: 'A-Hud', deploy: true },
		{ name: 'A-Camera', deploy: false }
	]);

	// A choice that could not be saved leaves the list as it was.
	await preview.click();
	await page.evaluate(() => (window as any).fail('set_client_mod_deployment'));
	await remoteTab.getByRole('button', { name: 'Deploy anyway A-Camera' }).click();
	await expect(remoteTab.getByRole('button', { name: 'Deploy anyway A-Camera' })).toBeEnabled();
	await expect(deploy).toBeEnabled();
});

const commands = (page: Page) =>
	page.evaluate(() => (window as any).calls.map((call: any) => call.cmd) as string[]);

async function publishAndPreview(page: Page) {
	await page
		.getByRole('tabpanel', { name: 'Remote server' })
		.getByRole('button', { name: 'Publish and deploy' })
		.click();
	await page
		.getByRole('dialog', { name: 'Publish update' })
		.getByRole('button', { name: 'Publish and preview' })
		.click();
}

test('Publish and deploy publishes, previews the mods, and waits for Deploy', async ({ page }) => {
	await page.goto('/tests/dialog/?status=upToDate&authUser=1');
	const remoteTab = page.getByRole('tabpanel', { name: 'Remote server' });
	await publishAndPreview(page);

	await expect(remoteTab.getByText('File changes (3)')).toBeVisible();
	await expect(remoteTab.getByText('Server update available. Preview the changes.')).toBeVisible();
	expect(await lastSelection(page, 'preview_server_sync')).toEqual(modsOnlySelection);
	const sent = await commands(page);
	expect(sent.indexOf('push_sync_profile')).toBeGreaterThan(-1);
	expect(sent.indexOf('preview_server_sync')).toBeGreaterThan(sent.indexOf('push_sync_profile'));
	expect(sent).not.toContain('deploy_server_sync');

	await remoteTab.getByRole('button', { name: 'Deploy', exact: true }).click();
	await expect(remoteTab.getByText('Server is up to date')).toBeVisible();
});

test('Publish and deploy publishes nothing when the server cannot be read', async ({ page }) => {
	await page.goto('/tests/dialog/?authUser=1');
	await publishAndPreview(page);

	const shown = () =>
		page.evaluate(
			() =>
				(window as any).calls.findLast((call: any) => call.cmd === 'plugin:dialog|message')?.args
					.message
		);
	await expect.poll(shown).toContain("Gale couldn't read the server, so nothing was published.");
	await expect(page.getByRole('button', { name: 'Publish and preview' })).toBeEnabled();
	expect(await commands(page)).not.toContain('push_sync_profile');
});

test('switching profiles while publishing previews neither profile', async ({ page }) => {
	await page.goto('/tests/dialog/?status=upToDate&authUser=1');
	await page.evaluate(() => (window as any).hold('push_sync_profile'));
	await publishAndPreview(page);
	await expect.poll(() => commands(page)).toContain('push_sync_profile');

	await page.keyboard.press('Escape');
	await page.evaluate(() => (window as any).switchProfile(2));
	await expect(page.getByText("This profile hasn't been published yet.")).toBeVisible();
	await page.evaluate(() => (window as any).release());
	await expect(page.getByText('Published update to synced profile.')).toBeVisible();
	expect(await commands(page)).not.toContain('preview_server_sync');
});
