import * as api from '$lib/api';
import type {
	DeploySelection,
	PlanConfigEntry,
	ProfileInfo,
	RestartOutcome,
	RestartPolicy,
	ServerSyncPreview,
	ServerSyncOperationProgress as OperationProgress,
	ServerSyncResult,
	ServerSyncStatus,
	SyncConfigUpdatePolicy
} from '$lib/types';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { confirm, message } from '@tauri-apps/plugin-dialog';
import profiles from '$lib/state/profile.svelte';
import { m } from '$lib/paraglide/messages';
import { pushInfoToast } from '$lib/toast';
import type { ServerFormState } from './serverForm.svelte';

/// What the user decided for one config path.
type Decision = 'apply' | 'restore' | 'decline';

/// Which payload a preview or deploy targets.
type PreviewScope = 'mods' | 'configs';

/// What the server is running, compared to the latest publication.
export type RemoteDeployState =
	/// The first check of the server is still running.
	| 'checking'
	/// A publication newer than the deployed one exists.
	| 'pending'
	| 'upToDate'
	| 'neverDeployed'
	/// A deployment stopped partway.
	| 'incomplete'
	/// The server couldn't be read.
	| 'unavailable'
	/// Mods are on the server but freshness is unknown. For example, the last
	/// operation was a config push or predates publication tracking.
	| 'deployed';

function remoteDeployState(
	status: ServerSyncStatus | null,
	checked: boolean,
	profile: ProfileInfo | null
): RemoteDeployState {
	if (!status) return checked ? 'unavailable' : 'checking';
	// Nothing published means nothing is deployable. Never claim
	// "up to date" without a publication to compare against.
	if (status.publicationRevision == null) return 'neverDeployed';
	if (!status.server) return 'unavailable';
	if (status.server.deployedMods == null) return 'neverDeployed';
	if (status.server.deployedMods.kind === 'incomplete') return 'incomplete';
	// Only a mods operation tied to a publication says anything about freshness.
	const lastOperation = status.server.lastOperation;
	if (lastOperation?.modsRevision == null || lastOperation.publicationRevision == null) {
		return 'deployed';
	}
	if (Date.parse(lastOperation.publicationRevision) < Date.parse(status.publicationRevision)) {
		// Publishing only config files doesn't change the mods, which the
		// profile knows as long as it has seen the latest publication.
		const seen = profile?.sync && Date.parse(profile.sync.updatedAt);
		const sameMods =
			profile?.serverUpdatePending === false &&
			seen != null &&
			seen >= Date.parse(status.publicationRevision);
		if (!sameMods) return 'pending';
	}
	return lastOperation.status === 'succeeded' ? 'upToDate' : 'deployed';
}

/// The status/preview/deploy state for the remote tab of one profile; a
/// profile switch replaces the instance. Credentials come from the
/// connection fields on the same page. Typed but unsaved values are passed
/// so the user can preview before saving.
export class RemoteSync {
	#form: ServerFormState;

	/// The scope of `this.preview`, committed when a preview succeeds.
	/// Mods are the routine deployment; configs are a separate explicit
	/// push. The server owns its config files after setup, so they are
	/// never bundled into the primary sync operation.
	previewScope = $state<PreviewScope>('mods');
	decisions = $state<Record<string, Decision>>({});
	status = $state<ServerSyncStatus | null>(null);
	// Keep the completed operation's restart state until a refresh replaces it.
	#confirmedRestartRequired = $state<boolean | null>(null);
	restartRequired = $derived(
		this.#confirmedRestartRequired ?? this.status?.server?.restartRequired ?? false
	);
	preview = $state<ServerSyncPreview | null>(null);
	result = $state<ServerSyncResult | null>(null);
	restartPolicy = $state<RestartPolicy>('manual');
	approvedInput = $state('');
	currentInput = $derived(
		JSON.stringify({ selection: this.selection(), restartPolicy: this.restartPolicy })
	);
	previewDirty = $derived(!this.preview || this.approvedInput !== this.currentInput);
	/// The workflow the shared Preview action continues. A fresh start
	/// is always mods; configs are entered through the section's own
	/// button.
	activeScope = $derived<PreviewScope>(this.preview ? this.previewScope : 'mods');
	loadingStatus = $state(false);
	previewingScope = $state<PreviewScope | null>(null);
	previewing = $derived(this.previewingScope !== null);
	deploying = $state(false);
	progress = $state<OperationProgress | null>(null);
	activeRun = $state<{ id: string; operation: 'preview' | 'deploy' } | null>(null);
	failedOperation = $state<'preview' | 'deploy' | null>(null);
	elapsedSeconds = $state(0);
	lastRefreshAt = $state<Date | null>(null);
	/// Set once the first check of the server settles, success or failure.
	checked = $state(false);
	deployState = $derived(remoteDeployState(this.status, this.checked, profiles.active));
	#startedAt = 0;
	#elapsedTimer: ReturnType<typeof setInterval> | null = null;
	/// Policy picks still being confirmed by the backend. While a save is in
	/// flight the override is what the dropdown shows; once it lands the value
	/// is folded into the preview entry, and on failure the override is dropped
	/// so the control falls back to the last confirmed policy.
	policyOverrides = $state<Record<string, SyncConfigUpdatePolicy>>({});
	acknowledgingRestart = $state(false);
	restarting = $state(false);
	reviewOnly = $state(false);
	loadingPreferences = $state(false);
	savingPreferences = $state(false);
	savingPolicy = $state(false);
	savingClientMod = $state(false);
	mounted = $state(false);
	#unlisten: UnlistenFn | null = null;

	busy = $derived(
		this.previewing ||
			this.deploying ||
			this.savingPolicy ||
			this.savingClientMod ||
			this.savingPreferences ||
			this.acknowledgingRestart ||
			this.restarting
	);
	remainingDecisions = $derived(
		this.preview?.plan.configEntries.filter(
			(entry) => entry.action === 'pending' && !this.decisions[entry.path]
		).length ?? 0
	);
	noChanges = $derived(
		this.previewScope === 'mods' &&
			this.preview != null &&
			this.preview.plan.uploads.length === 0 &&
			this.preview.plan.removals.length === 0
	);
	visibleConfigEntries = $derived.by(() => {
		const entries = this.preview?.plan.configEntries ?? [];
		return entries
			.filter((entry) => !this.reviewOnly || entry.action === 'pending')
			.sort((a, b) => Number(b.action === 'pending') - Number(a.action === 'pending'));
	});

	constructor(form: ServerFormState) {
		this.#form = form;
	}

	get password() {
		return this.#form.credentials.remotePassword.value;
	}

	/// Called when the remote tab becomes visible. Returns the teardown.
	mount() {
		this.mounted = true;
		void this.loadPreferences();
		void this.loadStatus().catch(() => {});
		void listen<OperationProgress>('server_sync_operation_progress', (event) =>
			this.acceptProgress(event.payload)
		).then((unlisten) => (this.#unlisten = unlisten));

		return () => {
			this.mounted = false;
			this.#unlisten?.();
			this.#unlisten = null;
			this.stopElapsedTimer();
			this.activeRun = null;
			this.failedOperation = null;
			this.decisions = {};
			this.reviewOnly = false;
			this.preview = null;
			this.policyOverrides = {};
			this.result = null;
			this.progress = null;
			this.approvedInput = '';
			this.checked = false;
		};
	}

	stopElapsedTimer() {
		if (this.#elapsedTimer) clearInterval(this.#elapsedTimer);
		this.#elapsedTimer = null;
	}

	acceptProgress(update: OperationProgress) {
		if (
			!this.mounted ||
			this.activeRun?.id !== update.runId ||
			this.activeRun.operation !== update.operation
		)
			return;
		if (this.progress?.status === 'failed' && update.status === 'running') return;
		if (this.progress && update.completedPhases < this.progress.completedPhases) return;
		if (
			this.progress &&
			update.completedPhases === this.progress.completedPhases &&
			update.completed < this.progress.completed
		)
			return;
		this.progress = update;
	}

	beginOperation(operation: 'preview' | 'deploy'): string {
		this.stopElapsedTimer();
		const id = crypto.randomUUID();
		this.activeRun = { id, operation };
		this.failedOperation = null;
		this.progress = null;
		this.#startedAt = Date.now();
		this.elapsedSeconds = 0;
		this.#elapsedTimer = setInterval(() => {
			if (this.activeRun?.id === id)
				this.elapsedSeconds = Math.floor((Date.now() - this.#startedAt) / 1000);
		}, 1000);
		return id;
	}

	failOperation(id: string, operation: 'preview' | 'deploy') {
		if (this.activeRun?.id !== id || !this.mounted) return;
		if (this.progress) this.progress = { ...this.progress, status: 'failed' };
		this.failedOperation = operation;
		this.activeRun = null;
		this.stopElapsedTimer();
	}

	completeOperation(id: string) {
		if (this.activeRun?.id !== id || !this.mounted) return false;
		this.activeRun = null;
		this.failedOperation = null;
		this.progress = null;
		this.stopElapsedTimer();
		return true;
	}

	#statusSeq = 0;
	/// Answers to checks up to this one are out of date: a later check was
	/// already applied, or Gale changed the server since they started.
	#staleStatusSeq = 0;
	#visibleStatusSeq = 0;

	/// Reads the deployment state from the server. Silent calls never touch
	/// the loading flags and keep the last status when they fail.
	async loadStatus({ silent = false } = {}) {
		if (!this.mounted) return;
		const seq = ++this.#statusSeq;
		if (!silent) {
			this.#visibleStatusSeq = seq;
			this.loadingStatus = true;
		}
		try {
			const next = await api.profile.server.getSyncStatus(
				this.password,
				silent ? { quiet: true } : undefined
			);
			if (seq <= this.#staleStatusSeq) return;

			// The backend reports a part it couldn't read as a warning. A silent
			// call must not replace a better known status with that.
			const degraded =
				(this.status?.server != null && next.server == null) ||
				(this.status?.publicationRevision != null && next.publicationRevision == null);
			if (silent && degraded) return;

			this.#staleStatusSeq = seq;
			if (next.server != null) this.#confirmedRestartRequired = null;
			this.status = next;
			this.lastRefreshAt = new Date();
		} catch (e) {
			if (!silent) throw e;
		} finally {
			if (seq === this.#visibleStatusSeq) {
				this.loadingStatus = false;
				this.checked = true;
			}
		}
	}

	/// Takes the restart state from an operation that just changed the server,
	/// then reads the rest of the status in the background.
	#serverChanged(restartRequired: boolean) {
		this.#staleStatusSeq = this.#statusSeq;
		this.#confirmedRestartRequired = restartRequired;
		this.preview = null;
		this.approvedInput = '';
		void this.loadStatus({ silent: true });
	}

	async loadPreferences() {
		this.loadingPreferences = true;
		try {
			const preferences = await api.profile.server.getSyncDialogPreferences();
			this.restartPolicy = preferences.restartPolicy;
		} finally {
			this.loadingPreferences = false;
		}
	}

	async savePreferences(nextRestartPolicy: RestartPolicy) {
		const previous = this.restartPolicy;
		this.restartPolicy = nextRestartPolicy;
		this.savingPreferences = true;
		try {
			await api.profile.server.setSyncDialogPreferences({
				restartPolicy: nextRestartPolicy
			});
		} catch (error) {
			this.restartPolicy = previous;
			await message(error instanceof Error ? error.message : String(error), {
				title: m.serverPage_title(),
				kind: 'error'
			});
		} finally {
			this.savingPreferences = false;
		}
	}

	selection(scope: PreviewScope = this.previewScope): DeploySelection {
		const applyConfigs: string[] = [];
		const restoreConfigs: string[] = [];
		const declineConfigs: string[] = [];

		// A mods operation must serialize as literally config-free. Only
		// the config workflow may carry decisions into the selection.
		if (scope === 'configs') {
			for (const [path, decision] of Object.entries(this.decisions)) {
				if (decision === 'decline') {
					declineConfigs.push(path);
				} else {
					applyConfigs.push(path);
					// Restoring recreates a file the server side deleted; the
					// planner requires the extra authorization for that case.
					if (decision === 'restore') restoreConfigs.push(path);
				}
			}
		}

		return {
			includeMods: scope === 'mods',
			includeConfigs: scope === 'configs',
			applyConfigs,
			restoreConfigs,
			declineConfigs
		};
	}

	/// Publishing first and then failing to reach the server would leave
	/// everyone who updates ahead of it, so this is checked before publishing.
	async canPublish(): Promise<boolean> {
		let reason = '';
		try {
			await this.loadStatus();
			if (this.status?.server) return true;
			reason = this.status?.warnings.join('\n') ?? '';
		} catch (error) {
			reason = error instanceof Error ? error.message : String(error);
		}
		await message([m.serverSync_publishUnavailable(), reason].filter(Boolean).join('\n\n'), {
			title: m.serverSync_publishAndDeploy(),
			kind: 'error'
		});
		return false;
	}

	/// Previews the mods that were just published. Does nothing if the user
	/// has left the page or switched profiles since.
	async previewPublished() {
		if (!this.mounted || this.busy) return;
		await this.#preview('mods');
		void this.loadStatus({ silent: true });
	}

	previewConfigs() {
		return this.#preview('configs');
	}

	repreview() {
		return this.#preview(this.activeScope);
	}

	/// Leaves the config review without a backend request; the shared
	/// Preview action falls back to the mods workflow.
	exitConfigs() {
		this.preview = null;
		this.decisions = {};
		this.approvedInput = '';
		this.reviewOnly = false;
		this.policyOverrides = {};
		this.previewScope = 'mods';
	}

	async #preview(scope: PreviewScope) {
		const runId = this.beginOperation('preview');
		this.previewingScope = scope;
		this.result = null;
		try {
			const selected = this.selection(scope);
			const policy = this.restartPolicy;
			// The restart policy is bound into the plan hash, so the approval
			// is only valid while this selection stands.
			const nextPreview = await api.profile.server.previewSync({
				selection: selected,
				restartPolicy: policy,
				runId,
				password: this.password
			});
			if (!this.completeOperation(runId)) return;
			this.previewScope = scope;
			if (scope === 'mods') this.decisions = {};
			this.preview = nextPreview;
			this.policyOverrides = {};
			this.approvedInput = JSON.stringify({ selection: selected, restartPolicy: policy });
		} catch (error) {
			this.failOperation(runId, 'preview');
			await message(error instanceof Error ? error.message : String(error), {
				title: m.serverSync_preview(),
				kind: 'error'
			});
		} finally {
			this.previewingScope = null;
		}
	}

	decide(path: string, decision: Decision | null) {
		if (decision === null) delete this.decisions[path];
		else this.decisions[path] = decision;
	}

	/// Stages one decision for every pending entry, overwriting earlier
	/// per-file picks. Apply restores files the server deleted.
	decideAll(decision: 'apply' | 'decline') {
		for (const entry of this.preview?.plan.configEntries ?? []) {
			if (entry.action !== 'pending') continue;
			this.decisions[entry.path] =
				decision === 'apply' && entry.reason === 'deletedLocally' ? 'restore' : decision;
		}
	}

	/// A persistent per-file policy for *future* revisions, distinct from
	/// the one-time Apply/Decline decision for the current conflict.
	async setPolicy(path: string, policy: SyncConfigUpdatePolicy) {
		this.approvedInput = '';
		this.savingPolicy = true;
		this.policyOverrides[path] = policy;
		try {
			await api.profile.server.setConfigPolicy(path, policy, this.password);
			// The command persists the policy but returns nothing, so the
			// confirmed value is folded into the rendered preview here.
			const entry = this.preview?.plan.configEntries.find((entry) => entry.path === path);
			if (entry) entry.policy = policy;
		} catch (error) {
			// The write never landed. Drop the pending pick before reporting
			// so the control falls back to the last confirmed policy.
			delete this.policyOverrides[path];
			await message(error instanceof Error ? error.message : String(error), {
				title: m.serverPage_title(),
				kind: 'error'
			});
		} finally {
			delete this.policyOverrides[path];
			this.savingPolicy = false;
		}
	}

	/// Remembers whether a client-only mod goes on the server. Other mods may
	/// depend on it, so only the next preview knows the full effect.
	async setClientMod(name: string, deploy: boolean) {
		this.savingClientMod = true;
		try {
			await api.profile.server.setClientModDeployment(name, deploy);
			this.approvedInput = '';
			const mod = this.preview?.clientOnlyMods.find((mod) => mod.name === name);
			if (mod) mod.deploy = deploy;
		} catch (error) {
			await message(error instanceof Error ? error.message : String(error), {
				title: m.serverPage_title(),
				kind: 'error'
			});
		} finally {
			this.savingClientMod = false;
		}
	}

	async acknowledgeRestart() {
		if (!(await confirm(m.serverSync_acknowledgeRestartConfirm()))) return;
		this.acknowledgingRestart = true;
		try {
			await api.profile.server.acknowledgeExternalRestart(this.password);
			this.#serverChanged(false);
		} catch (error) {
			await message(error instanceof Error ? error.message : String(error), {
				title: m.serverSync_acknowledgeRestartFailed(),
				kind: 'error'
			});
		} finally {
			this.acknowledgingRestart = false;
		}
	}

	/// Restarts the server for changes already deployed. The backend refuses
	/// while anyone is playing.
	async restartNow() {
		this.restarting = true;
		try {
			const { restart, warning } = await api.profile.server.restartOwed(this.password);
			if (this.result) this.result.restart = restart;
			this.#serverChanged(restart !== 'restarted');
			if (restart === 'restarted') {
				pushInfoToast({ message: m.serverSync_restartDone() });
			} else {
				await message(warning ?? this.restartLabel(restart), {
					title: m.serverSync_restartNow(),
					kind: 'warning'
				});
			}
		} catch (error) {
			await message(error instanceof Error ? error.message : String(error), {
				title: m.serverSync_restartNowFailed(),
				kind: 'error'
			});
		} finally {
			this.restarting = false;
		}
	}

	async deploy() {
		if (!this.preview || this.previewDirty) return;
		const runId = this.beginOperation('deploy');
		this.deploying = true;
		try {
			const nextResult = await api.profile.server.deploySync({
				selection: this.selection(),
				planHash: this.preview.plan.hash,
				restartPolicy: this.restartPolicy,
				runId,
				password: this.password
			});
			if (!this.completeOperation(runId)) return;
			this.result = nextResult;
			this.decisions = {};
			this.#serverChanged(nextResult.state.restartRequired);
		} catch (error) {
			this.failOperation(runId, 'deploy');
			// some files may have changed before it failed
			void this.loadStatus({ silent: true });
			await message(error instanceof Error ? error.message : String(error), {
				title: m.serverSync_deployFailedTitle(),
				kind: 'error'
			});
		} finally {
			this.deploying = false;
		}
	}

	actionLabel(entry: PlanConfigEntry): string {
		switch (entry.action) {
			case 'write':
				return m.serverSync_actionWrite();
			case 'markApplied':
				return m.serverSync_actionApplied();
			case 'decline':
				return m.serverSync_actionDeclined();
			case 'pending':
				return entry.reason === 'deletedLocally'
					? m.serverSync_reason_deletedFromServer()
					: m.serverSync_reason_modifiedOnServer();
			case 'unapplied':
				return m.serverSync_actionUnapplied();
		}
	}

	restartLabel(outcome: RestartOutcome): string {
		switch (outcome) {
			case 'restarted':
				return m.serverSync_restartDone();
			case 'awaitingManual':
				return m.serverSync_restartLeftManual();
			case 'awaitingEmpty':
				return m.serverSync_restartAwaitingEmpty();
			case 'startupUnverified':
				return m.serverSync_restartUnverified();
			case 'failed':
				return m.serverSync_restartFailed();
			case 'notRequired':
				return '';
		}
	}
}
