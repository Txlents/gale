<script lang="ts">
	import Button from '$lib/components/ui/Button.svelte';
	import InfoBox from '$lib/components/ui/InfoBox.svelte';
	import Spinner from '$lib/components/ui/Spinner.svelte';
	import profiles from '$lib/state/profile.svelte';
	import { timeSince } from '$lib/util';
	import { onMount } from 'svelte';
	import { m } from '$lib/paraglide/messages';
	import type { ServerFormState } from './serverForm.svelte';
	import type { RemoteSync } from './remoteSync.svelte';

	let { form, sync }: { form: ServerFormState; sync: RemoteSync } = $props();

	onMount(() => sync.mount());

	const statusText = $derived(
		{
			checking: m.serverSync_statusChecking(),
			unavailable: m.serverSync_statusUnavailable(),
			pending: m.serverSync_statusPending(),
			upToDate: m.serverSync_statusUpToDate(),
			neverDeployed: m.serverSync_statusNeverDeployed(),
			incomplete: m.serverSync_statusIncomplete(),
			deployed: m.serverSync_statusDeployed()
		}[sync.deployState]
	);
	const statusClass = $derived(
		sync.deployState === 'pending'
			? 'text-orange-600 dark:text-orange-400'
			: sync.deployState === 'upToDate'
				? 'text-green-600 dark:text-green-400'
				: sync.deployState === 'unavailable' || sync.deployState === 'incomplete'
					? 'text-red-600 dark:text-red-400'
					: 'text-primary-700 dark:text-primary-300'
	);

	const publishedAt = $derived(sync.status?.publicationRevision ?? null);
	const deployedAt = $derived(sync.status?.server?.lastOperation?.finishedAt ?? null);

	// A new publication changes what the server should be running.
	let seenPublication = $state<string | null | undefined>(undefined);
	$effect(() => {
		const updatedAt = profiles.active?.sync?.updatedAt ?? null;
		if (seenPublication === undefined) {
			seenPublication = updatedAt;
			return;
		}
		if (updatedAt !== seenPublication) {
			seenPublication = updatedAt;
			if (!sync.busy) void sync.loadStatus({ silent: true });
		}
	});
</script>

<div
	class="border-primary-300 dark:border-primary-600 bg-primary-50 dark:bg-primary-900 mt-4 rounded-lg border p-3 text-sm"
>
	<div class="flex items-center justify-between gap-3">
		<div class="flex min-w-0 items-center gap-2">
			{#if sync.deployState === 'checking'}
				<Spinner class="text-primary-500" />
			{/if}
			<span class={['font-medium', statusClass]}>
				{statusText}
			</span>
		</div>
		<div class="flex shrink-0 items-center gap-2">
			{#if sync.lastRefreshAt}
				<span class="text-primary-500 text-xs" title={sync.lastRefreshAt.toLocaleString()}
					>{m.serverSync_updatedAgo({ time: timeSince(sync.lastRefreshAt) })}</span
				>
			{/if}
			<Button
				size="md"
				color="primary"
				loading={sync.loadingStatus}
				disabled={sync.busy}
				onclick={() => void sync.loadStatus().catch(() => {})}
			>
				{m.serverSync_refresh()}
			</Button>
		</div>
	</div>
	<div class="text-primary-600 dark:text-primary-400 mt-2 flex flex-col gap-1">
		<div class="flex flex-wrap gap-x-4">
			{#if publishedAt}
				<span title={new Date(publishedAt).toLocaleString()}>
					{m.serverSync_publishedAgo({ time: timeSince(publishedAt) })}
				</span>
			{/if}
			{#if deployedAt}
				<span title={new Date(deployedAt).toLocaleString()}>
					{m.serverSync_lastDeployedAgo({ time: timeSince(deployedAt) })}
				</span>
			{/if}
		</div>
	</div>
</div>

{#if sync.restartRequired}
	<InfoBox type="warning">
		<div class="flex flex-wrap items-center justify-between gap-2">
			<span>{m.serverSync_restartRequired()}</span>
			<div class="flex flex-wrap gap-2">
				{#if form.canRestart}
					<Button
						icon="mdi:restart"
						disabled={sync.busy}
						loading={sync.restarting}
						onclick={() => sync.restartNow()}
					>
						{m.serverSync_restartNow()}
					</Button>
				{/if}
				<Button
					disabled={sync.busy}
					loading={sync.acknowledgingRestart}
					onclick={() => sync.acknowledgeRestart()}
				>
					{m.serverSync_acknowledgeRestart()}
				</Button>
			</div>
		</div>
	</InfoBox>
{/if}
{#each sync.status?.warnings ?? [] as warning (warning)}
	<InfoBox type="warning">{warning}</InfoBox>
{/each}
{#if sync.status?.credentialRequired}
	<InfoBox type="error">{m.serverSync_credentialRequired()}</InfoBox>
{/if}
