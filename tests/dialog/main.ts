import { mockIPC } from '@tauri-apps/api/mocks';
import { mount } from 'svelte';
import type { SyncConfigReviewState } from '$lib/types';
import '../../src/app.css';

const params = new URLSearchParams(location.search);
const saved = params.has('saved');
const statusCase = params.get('status') ?? '';
let settings: unknown = params.has('unset')
	? null
	: {
			location: params.has('local') ? 'local' : 'remote',
			local: {
				game: {
					type: 'valheim',
					serverName: 'Test server',
					world: 'Dedicated',
					port: 2456,
					publicServer: true,
					crossplay: false
				},
				extraArgs: ''
			},
			remote: {
				protocol: 'sftp',
				host: 'example.test',
				port: 22,
				username: 'test-user',
				serverDirectory: '/srv/server',
				authentication: 'password',
				privateKeyPath: '',
				trustedHostKey: null,
				trustedCertificate: null,
				hostControl: {
					provider: params.has('datHost') ? 'datHost' : 'none',
					datHostServerId: params.has('datHost') ? 'server-1' : '',
					datHostUsername: params.has('datHost') ? 'test-user' : ''
				}
			}
		};
let serverRunning = params.has('running');
let dialogAnswer = params.has('cancelStop') ? 'Cancel' : 'Ok';
// `?certificate=<fingerprint>` makes the remote present a certificate that
// only connects once that fingerprint is pinned.
const presentedCertificate = params.get('certificate');
const manyConfigs = params.has('many');
const plannedUnchanged = Number(params.get('unchanged') ?? '0');
const plannedUnmanaged = Number(params.get('unmanaged') ?? '0');
let restartRequired = params.has('restart');
// How many people `?datHost=1` reports on the server.
let players = Number(params.get('players') ?? '0');
// The publication whose mods the server runs. `?status=pending` leaves it behind
// the latest one.
let deployedPublication =
	statusCase === 'pending' ? '2026-09-21T00:00:00Z' : '2026-09-22T00:00:00Z';
let publicationRevision = '2026-09-22T00:00:00Z';
let mockAuthExpired = false;
let subscriberKeepsMods = false;
const profileId = params.get('profile') ?? 'first';
let activeId = 1;
let subscriberSyncedAt = params.has('upToDate') ? publicationRevision : '2026-01-01T00:00:00Z';
let subscriberUpdatedAt = params.has('staleSync') ? subscriberSyncedAt : publicationRevision;
const subscriberReview: SyncConfigReviewState = {
	pending: [
		{ path: 'BepInEx/config/custom.cfg', reason: 'modifiedLocally' },
		{ path: 'BepInEx/config/new.cfg', reason: 'newFile' },
		{ path: 'BepInEx/config/deleted.cfg', reason: 'deletedLocally' }
	],
	declined: [],
	policies: [
		{
			path: 'BepInEx/config/custom.cfg',
			policy: params.has('legacyPolicy') ? 'alwaysApply' : 'ask'
		},
		{ path: 'BepInEx/config/new.cfg', policy: 'ask' },
		{ path: 'BepInEx/config/deleted.cfg', policy: 'ask' }
	]
};
if (params.has('staleSync')) {
	subscriberReview.pending = subscriberReview.pending.slice(0, 1);
	subscriberReview.policies = subscriberReview.policies.slice(0, 1);
}
const preferences = JSON.parse(
	sessionStorage.getItem('mock-profile-preferences') ?? '{}'
) as Record<string, { restartPolicy: string }>;
const configEntries = manyConfigs
	? Array.from({ length: 12 }, (_, index) => ({
			path: `BepInEx/config/file-${String(index).padStart(3, '0')}.cfg`,
			action: index % 4 === 3 ? 'pending' : 'markApplied',
			reason: 'modifiedLocally',
			policy: 'ask'
		}))
	: params.has('mixed')
		? [
				...Array.from({ length: 5 }, (_, index) => ({
					path: `BepInEx/config/mixed-${String(index).padStart(2, '0')}.cfg`,
					action: 'pending',
					reason: 'modifiedLocally',
					policy: 'ask'
				})),
				...Array.from({ length: 3 }, (_, index) => ({
					path: `BepInEx/config/mixed-${String(index + 5).padStart(2, '0')}.cfg`,
					action: 'pending',
					reason: 'deletedLocally',
					policy: 'ask'
				})),
				{ path: 'BepInEx/config/mixed-08.cfg', action: 'markApplied', policy: 'ask' },
				{ path: 'BepInEx/config/mixed-09.cfg', action: 'markApplied', policy: 'ask' },
				{ path: 'BepInEx/config/mixed-10.cfg', action: 'write', policy: 'ask' },
				{ path: 'BepInEx/config/mixed-11.cfg', action: 'unapplied', policy: 'ask' },
				{ path: 'BepInEx/config/mixed-12.cfg', action: 'unapplied', policy: 'ask' },
				{ path: 'BepInEx/config/mixed-13.cfg', action: 'decline', policy: 'ask' },
				{ path: 'BepInEx/config/mixed-14.cfg', action: 'markApplied', policy: 'ask' },
				{ path: 'BepInEx/config/mixed-15.cfg', action: 'write', policy: 'ask' }
			]
		: [
				{
					path: 'BepInEx/config/test.cfg',
					action: 'pending',
					reason: 'deletedLocally',
					policy: 'ask'
				}
			];
// The plan mirrors the requested selection: config entries only exist
// when the preview targeted configs. A mods sync never computes them.
// While the server is behind, a mods-phase plan uploads files.
function planFor(selection: { includeMods: boolean; includeConfigs: boolean }) {
	const uploads =
		selection.includeMods && deployedPublication !== publicationRevision
			? Array.from({ length: 3 }, (_, index) => ({
					path: `BepInEx/plugins/Pending/mod-${index}.dll`,
					size: 1024,
					kind: 'payload'
				}))
			: [];
	return {
		hash: 'approved-plan',
		uploads,
		removals: [],
		unmanaged: Array.from({ length: plannedUnmanaged }, (_, index) => `Extra/file-${index}.dat`),
		uploadBytes: uploads.reduce((sum, upload) => sum + upload.size, 0),
		unchangedFiles: selection.includeMods ? plannedUnchanged : 0,
		modsPhase: selection.includeMods,
		configsPhase: selection.includeConfigs,
		configEntries: selection.includeConfigs ? configEntries : []
	};
}

// Server states the status panel reports in plain language.
function serverState() {
	switch (statusCase) {
		case 'upToDate':
		case 'pending':
			return {
				deployedMods: deploymentIncomplete
					? { kind: 'incomplete' }
					: { kind: 'revision', revision: deployedPublication },
				restartRequired,
				lastOperation: {
					id: 'op-1',
					publicationRevision: deployedPublication,
					modsRevision: deployedPublication,
					status: 'succeeded',
					summary: {
						uploadedFiles: 3,
						uploadedBytes: 3072,
						removedFiles: 0,
						configWrites: 0,
						unchangedFiles: 160
					},
					restart: 'notRequired',
					error: null,
					startedAt: '2026-09-22T00:00:00Z',
					finishedAt: '2026-09-22T00:01:00Z'
				}
			};
		default:
			return restartRequired ? { restartRequired, deployedMods: null, lastOperation: null } : null;
	}
}

let deploymentIncomplete = false;
// `?clientMods=1` publishes these. Choices take effect in the next preview.
const clientOnlyMods = params.has('clientMods')
	? [
			{ name: 'A-Hud', deploy: false, requiredBy: null },
			{ name: 'A-Camera', deploy: true, requiredBy: null },
			{ name: 'A-Library', deploy: true, requiredBy: 'A-Content' }
		]
	: [];
const calls: { cmd: string; args: any }[] = [];
let held = params.has('launchMode') ? 'plugin:store|entries' : '';
const heldResolvers = new Set<() => void>();
const heldInitialSettings = new Set<() => void>();
const failing = new Set<string>();
if (params.has('failStatus')) failing.add('get_server_sync_status');
if (params.has('holdStatus')) held = 'get_server_sync_status';
const progressListeners = new Set<number>();
const authListeners = new Set<number>();
function latestRun() {
	return calls.findLast((call) => ['preview_server_sync', 'deploy_server_sync'].includes(call.cmd));
}

function progressPayload(patch: Record<string, unknown>) {
	const operation = latestRun();
	return {
		runId: operation?.args.request.runId ?? '',
		operation: operation?.cmd === 'deploy_server_sync' ? 'deploy' : 'preview',
		status: 'running',
		phase: 'verifyingPayload',
		completedPhases: 7,
		totalPhases: operation?.cmd === 'deploy_server_sync' ? 12 : 9,
		completed: 0,
		total: 24,
		completedBytes: null,
		totalBytes: null,
		item: null,
		...patch
	};
}

Object.assign(window, {
	calls,
	hold: (cmd: string) => {
		held = cmd;
	},
	release: () => {
		held = '';
		for (const resolve of heldResolvers) resolve();
		heldResolvers.clear();
	},
	releaseInitialSettings: () => {
		for (const resolve of heldInitialSettings) resolve();
		heldInitialSettings.clear();
	},
	fail: (cmd: string) => {
		failing.add(cmd);
	},
	answerDialogs: (answer: 'Ok' | 'Cancel') => {
		dialogAnswer = answer;
	},
	unfail: (cmd: string) => {
		failing.delete(cmd);
	},
	setPublicationRevision: (revision: string) => {
		publicationRevision = revision;
	},
	leaveDeploymentIncomplete: () => {
		deploymentIncomplete = true;
		restartRequired = true;
	},
	setPlayers: (count: number) => {
		players = count;
	},
	emitProgress: (patch: Record<string, unknown>) => {
		for (const handler of progressListeners) {
			(window as any).__TAURI_INTERNALS__.runCallback(handler, {
				event: 'server_sync_operation_progress',
				payload: progressPayload(patch)
			});
		}
	},
	authListenerCount: () => authListeners.size,
	expireAuth: () => {
		mockAuthExpired = true;
		for (const handler of authListeners) {
			(window as any).__TAURI_INTERNALS__.runCallback(handler, {
				event: 'sync_session_expired',
				payload: null
			});
		}
	}
});

mockIPC(async (cmd, args) => {
	// The profile a call belongs to is fixed when it arrives. A held
	// response still describes the profile it was issued for.
	const callProfile = activeId;
	calls.push({ cmd, args: structuredClone(args) });
	if (cmd === held)
		await new Promise<void>((resolve) => {
			heldResolvers.add(resolve);
		});
	if (
		cmd === 'get_dedicated_server_settings' &&
		callProfile === 1 &&
		params.has('holdInitialSettings')
	)
		await new Promise<void>((resolve) => {
			heldInitialSettings.add(resolve);
		});
	if (failing.has(cmd))
		throw { message: `Simulated failure: ${cmd}`, detail: `Simulated failure: ${cmd}` };
	switch (cmd) {
		case 'get_game_info':
			return {
				active: {
					name: 'Valheim',
					slug: 'valheim',
					platforms: ['steam'],
					favorite: false,
					modLoader: 'BepInEx',
					popular: false,
					backends: ['Thunderstore'],
					dedicatedServer: { platforms: ['steam'], defaultPort: 2456 }
				},
				all: [],
				favorites: [],
				lastUpdated: ''
			};
		case 'get_profile_info':
			return {
				profiles: [
					{
						id: 1,
						name: 'Test profile',
						modCount: 3,
						sync: {
							id: 'sync-1',
							owner: { discordId: '1', name: 'owner', displayName: 'Owner', avatar: null },
							syncedAt:
								params.get('component') === 'sync' ? subscriberSyncedAt : '2026-01-01T00:00:00Z',
							updatedAt:
								params.get('component') === 'sync' ? subscriberUpdatedAt : '2026-09-22T00:00:00Z',
							missing: false,
							preserveExtras: subscriberKeepsMods,
							syncedMods: null
						},
						customArgs: '',
						missing: false,
						serverUpdatePending: params.has('sidebar') ? params.get('sidebar') === 'pending' : null
					},
					{
						id: 2,
						name: 'Second profile',
						modCount: 0,
						sync: null,
						customArgs: '',
						missing: false,
						serverUpdatePending: null
					}
				],
				activeId
			};
		case 'get_categories':
			return [];
		case 'get_user':
			return params.has('authUser') && !mockAuthExpired
				? { discordId: '1', name: 'owner', displayName: 'Owner', avatar: null }
				: null;
		case 'get_sync_config_files':
			return [
				{ path: 'BepInEx/config/new.cfg', size: 10, status: 'new' },
				{ path: 'BepInEx/config/modified.cfg', size: 20, status: 'modified' },
				{ path: 'BepInEx/config/published.cfg', size: 30, status: 'published' },
				{
					path: 'BepInEx/config/ArgusMagnus.ServersideQoL.cfg',
					size: null,
					status: 'removed'
				}
			];
		case 'push_sync_profile':
			publicationRevision = '2026-09-23T00:00:00Z';
			return;
		case 'get_config_files':
			return [];
		case 'get_pending_sync_config':
			return structuredClone(subscriberReview);
		case 'fetch_sync_profile': {
			subscriberUpdatedAt = publicationRevision;
			const { default: profiles } = await import('$lib/state/profile.svelte');
			await profiles.refresh();
			return;
		}
		case 'set_sync_preserve_extras': {
			subscriberKeepsMods = (args as any).preserveExtras;
			const { default: profiles } = await import('$lib/state/profile.svelte');
			await profiles.refresh();
			return;
		}
		case 'pull_sync_profile': {
			subscriberSyncedAt = publicationRevision;
			const { default: profiles } = await import('$lib/state/profile.svelte');
			await profiles.refresh();
			return { installed: [], pending: structuredClone(subscriberReview.pending) };
		}
		case 'apply_sync_config': {
			const files = args && 'files' in args ? args.files : undefined;
			if (!Array.isArray(files) || !files.every((file) => typeof file === 'string')) {
				throw new Error('Expected selected config paths');
			}
			subscriberReview.pending = subscriberReview.pending.filter(
				(item) => !files.includes(item.path)
			);
			subscriberReview.declined = subscriberReview.declined.filter(
				(item) => !files.includes(item.path)
			);
			return files;
		}
		case 'decline_sync_config': {
			const files = args && 'files' in args ? args.files : undefined;
			if (!Array.isArray(files)) throw new Error('Expected selected config paths');
			subscriberReview.declined.push(
				...subscriberReview.pending.filter((item) => files.includes(item.path))
			);
			subscriberReview.pending = subscriberReview.pending.filter(
				(item) => !files.includes(item.path)
			);
			return;
		}
		case 'set_sync_config_policy': {
			const file = args && 'file' in args ? args.file : undefined;
			const entry = subscriberReview.policies.find((item) => item.path === file);
			const policy = args && 'policy' in args ? args.policy : undefined;
			if (!entry || (policy !== 'ask' && policy !== 'alwaysKeep')) {
				throw new Error('Expected a published config and review policy');
			}
			entry.policy = policy;
			return;
		}
		case 'get_dedicated_server_settings':
			if (settings == null) return null;
			// The second profile deploys to a host of its own.
			if (callProfile === 2) {
				const second = structuredClone(settings) as any;
				second.remote.host = 'second.example.test';
				return second;
			}
			return settings;
		case 'get_saved_server_credentials':
			return {
				gamePassword: saved,
				sftpPassword: saved,
				ftpPassword: saved,
				sshKeyPassphrase: saved,
				datHostPassword: saved
			};
		case 'get_dedicated_server_status':
			return serverRunning
				? {
						state: 'running',
						profileId: 1,
						gameSlug: 'valheim',
						pid: 123,
						serverDir: '/test',
						stopping: false
					}
				: { state: 'stopped' };
		case 'force_stop_dedicated_server':
			serverRunning = false;
			return;
		case 'set_dedicated_server_settings':
			settings = structuredClone((args as any).request.settings);
			return;
		case 'test_remote_server_connection':
			if (
				presentedCertificate &&
				(args as any).request.settings.trustedCertificate !== presentedCertificate
			)
				return { status: 'certificateUntrusted', fingerprint: presentedCertificate };
			return { status: 'connected', encrypted: true };
		case 'plugin:event|listen':
			if ((args as any).event === 'sync_session_expired') {
				authListeners.add((args as any).handler);
				return (args as any).handler;
			}
			if ((args as any).event === 'server_sync_operation_progress') {
				progressListeners.add((args as any).handler);
				return (args as any).handler;
			}
			return calls.length;
		case 'plugin:event|unlisten':
			progressListeners.delete((args as any).id);
			authListeners.delete((args as any).id);
			return;
		case 'plugin:dialog|message':
			if (params.get('component') === 'regression' && (args as any).buttons === 'OkCancel')
				return params.has('confirmClose') ? 'Ok' : 'Cancel';
			return dialogAnswer;
		case 'plugin:store|load':
			return;
		case 'plugin:store|entries':
			return params.has('launchMode')
				? [['launchMode', JSON.stringify(params.get('launchMode'))]]
				: [];
		case 'plugin:store|set':
		case 'plugin:store|save':
			return;
		case 'has_pending_installations':
			return false;
		case 'get_prefs':
			return { gamePrefs: { valheim: { platform: 'steam', launchMode: { type: 'direct' } } } };
		case 'launch_game':
			return;
		case 'log_err':
			return;
		case 'get_server_sync_status':
			// The second profile has never been published or deployed.
			// A profile switch must show its state, not profile 1's.
			if (callProfile === 2)
				return {
					publicationRevision: null,
					server: null,
					credentialRequired: false,
					warnings: []
				};
			return {
				// A publication normally exists. `nopub` models a profile
				// that has never been published.
				publicationRevision: params.has('nopub') ? null : publicationRevision,
				server: serverState(),
				credentialRequired: false,
				warnings: []
			};
		case 'get_sync_dialog_preferences':
			return preferences[profileId] ?? { restartPolicy: 'manual' };
		case 'set_sync_dialog_preferences':
			preferences[profileId] = (args as any).preferences;
			sessionStorage.setItem('mock-profile-preferences', JSON.stringify(preferences));
			return;
		case 'acknowledge_external_server_restart':
			restartRequired = false;
			return;
		case 'restart_owed_server':
			if (players > 0) {
				const reason =
					players === 1 ? '1 player is on the server' : `${players} players are on the server`;
				throw { message: reason, detail: reason };
			}
			restartRequired = false;
			return { restart: 'restarted', warning: null };
		case 'preview_server_sync':
			return {
				plan: planFor((args as any).request.selection),
				warnings: [],
				clientOnlyMods: (args as any).request.selection.includeMods
					? structuredClone(clientOnlyMods)
					: []
			};
		case 'set_client_mod_deployment': {
			const { name, deploy } = args as any;
			clientOnlyMods.find((mod) => mod.name === name)!.deploy = deploy;
			return;
		}
		case 'set_server_config_policy':
			// The real command returns nothing; the page reflects the saved
			// policy itself rather than waiting on a mutated preview.
			return;
		case 'deploy_server_sync': {
			const selection = (args as any).request.selection;
			const plan = planFor(selection);
			if (selection.includeMods) {
				// With `?datHost=1` the files are in place but people are playing.
				if (params.has('datHost') && players > 0) restartRequired = true;
				deployedPublication = publicationRevision;
			}
			return {
				plan,
				state: { ...serverState(), restartRequired },
				summary: {
					uploadedFiles: 0,
					uploadedBytes: 0,
					removedFiles: 0,
					configWrites: 0,
					unchangedFiles: 0
				},
				restart: restartRequired ? 'awaitingEmpty' : 'notRequired',
				failedConfigWrites: [],
				warnings: []
			};
		}
		default:
			throw new Error(`Unexpected IPC: ${cmd}`);
	}
});

document.documentElement.classList.add('dark');

// Install IPC before importing the application's event subscriptions.
if (params.get('component') === 'regression') {
	const { default: RegressionHarness } = await import('./RegressionHarness.svelte');
	mount(RegressionHarness, { target: document.getElementById('app')! });
} else if (params.get('component') === 'publish') {
	const { default: PublishHarness } = await import('./PublishHarness.svelte');
	mount(PublishHarness, { target: document.getElementById('app')! });
} else if (params.get('component') === 'sync') {
	const { default: SyncHarness } = await import('./SyncHarness.svelte');
	mount(SyncHarness, { target: document.getElementById('app')! });
} else {
	const { default: Harness } = await import('./Harness.svelte');
	const { default: profiles } = await import('$lib/state/profile.svelte');
	Object.assign(window, {
		switchProfile: async (id: number) => {
			activeId = id;
			await profiles.refresh();
		}
	});
	mount(Harness, { target: document.getElementById('app')! });
}
