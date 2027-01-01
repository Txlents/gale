import { invoke } from '$lib/invoke';
import type {
	DedicatedServerStatus,
	DeploySelection,
	ProfileServerSettings,
	RemoteConnectionTestResult,
	RemoteServerSettings,
	RestartPolicy,
	SavedServerCredentials,
	ServerRestartResult,
	SyncDialogPreferences,
	ServerSyncPreview,
	ServerSyncResult,
	ServerSyncStatus,
	SyncConfigUpdatePolicy
} from '$lib/types';

export const getSettings = (options?: { quiet?: boolean }) =>
	invoke<ProfileServerSettings | null>('get_dedicated_server_settings', undefined, options);

export const getSyncDialogPreferences = () =>
	invoke<SyncDialogPreferences>('get_sync_dialog_preferences');

/// Which server credentials are stored for the active profile. Values
/// are never returned, only presence flags for "saved" markers.
export const getSavedCredentials = () =>
	invoke<SavedServerCredentials>('get_saved_server_credentials');

export const setSyncDialogPreferences = (preferences: SyncDialogPreferences) =>
	invoke('set_sync_dialog_preferences', { preferences });

/// One credential as the form keeps it: the typed value (may be empty)
/// and whether it should stay stored across saves.
export type CredentialInput = { value: string; remember: boolean };

export type ServerCredentials = {
	gamePassword: CredentialInput;
	remotePassword: CredentialInput;
	datHostPassword: CredentialInput;
};

const settingsRequest = (settings: ProfileServerSettings, credentials: ServerCredentials) => ({
	settings,
	remotePassword: credentials.remotePassword.value,
	rememberRemotePassword: credentials.remotePassword.remember,
	datHostPassword: credentials.datHostPassword.value,
	rememberDatHostPassword: credentials.datHostPassword.remember,
	gamePassword: credentials.gamePassword.value,
	rememberGamePassword: credentials.gamePassword.remember
});

/// Persists settings and credentials together. An empty value leaves a
/// stored credential untouched; each `remember` flag controls only its
/// own credential. Setting it to `false` clears that credential.
export const setSettings = (settings: ProfileServerSettings, credentials: ServerCredentials) =>
	invoke('set_dedicated_server_settings', { request: settingsRequest(settings, credentials) });

/// Saves `settings` and launches with them. `rememberPassword` controls
/// whether the provided (or stored) password stays in the credential store.
export const launch = (
	settings: ProfileServerSettings,
	password: string,
	rememberPassword: boolean
) =>
	invoke<DedicatedServerStatus>('launch_dedicated_server', {
		request: { settings, password, rememberPassword }
	});

/// Tests the remote transport without saving settings or credentials.
export const testRemoteConnection = (settings: RemoteServerSettings, password: string) =>
	invoke<RemoteConnectionTestResult>('test_remote_server_connection', {
		request: { settings, password }
	});

export const getStatus = () => invoke<DedicatedServerStatus>('get_dedicated_server_status');

export const openDir = () => invoke('open_dedicated_server_dir');

export const forceStop = () => invoke('force_stop_dedicated_server');

// ---------- selective server synchronization ----------

/// Reads the deployment state from the server. A typed `password`
/// overrides the stored one here and in the requests below.
export const getSyncStatus = (password = '', options?: { quiet?: boolean }) =>
	invoke<ServerSyncStatus>('get_server_sync_status', { request: { password } }, options);

/// The restart policy is bound into the plan hash. A preview only stays
/// deployable while the selected policy is unchanged.
export type PreviewSyncRequest = {
	selection: DeploySelection;
	restartPolicy: RestartPolicy;
	runId: string;
	password: string;
};

export const previewSync = (request: PreviewSyncRequest) =>
	invoke<ServerSyncPreview>('preview_server_sync', { request });

export type DeploySyncRequest = PreviewSyncRequest & { planHash: string };

export const deploySync = (request: DeploySyncRequest) =>
	invoke<ServerSyncResult>('deploy_server_sync', { request });

/// Restarts the server for changes that are already deployed. Refused
/// while anyone is playing, or when the host can't tell.
export const restartOwed = (password = '') =>
	invoke<ServerRestartResult>('restart_owed_server', { request: { password } });

/// The backend derives the publication pin itself, so callers never
/// supply it and a policy can't be anchored to the wrong revision.
export const setConfigPolicy = (path: string, policy: SyncConfigUpdatePolicy, password = '') =>
	invoke('set_server_config_policy', { request: { path, policy, password } });

/// Remembers whether to deploy a client-only mod. Takes effect in the next
/// preview.
export const setClientModDeployment = (name: string, deploy: boolean) =>
	invoke('set_client_mod_deployment', { name, deploy });

export const acknowledgeExternalRestart = (password = '') =>
	invoke('acknowledge_external_server_restart', { request: { password } });
