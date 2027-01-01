import * as api from '$lib/api';
import type { ServerCredentials } from '$lib/api/profile/server';
import type {
	ProfileServerSettings,
	RemoteServerSettings,
	RemoteProtocol,
	SavedServerCredentials,
	TransportSettings
} from '$lib/types';
import games from '$lib/state/game.svelte';
import profiles from '$lib/state/profile.svelte';
import { confirm, message, open as openDialog } from '@tauri-apps/plugin-dialog';
import { m } from '$lib/paraglide/messages';
import { pushInfoToast } from '$lib/toast';

export const DEFAULT_SFTP_PORT = '22';
export const DEFAULT_FTP_PORT = '21';
const FALLBACK_SERVER_PORT = 2456;
const MAX_PORT = 65535;

/// Initial settings built from the active game, for profiles that have
/// never configured a dedicated server.
export function defaultSettings(): ProfileServerSettings {
	const game = games.active;
	return {
		location: 'local',
		serverName: game ? `${game.name} Server` : 'Dedicated Server',
		world: game?.slug === 'valheim' ? 'Dedicated' : '',
		port: game?.dedicatedServer?.defaultPort || FALLBACK_SERVER_PORT,
		publicServer: true,
		crossplay: false,
		extraArgs: '',
		remote: {
			transport: {
				protocol: 'sftp',
				host: '',
				port: Number(DEFAULT_SFTP_PORT),
				username: '',
				serverDirectory: '/',
				authentication: 'password',
				privateKeyPath: '',
				trustedHostKey: null,
				trustedCertificate: null
			},
			hostControl: { provider: 'none', datHostServerId: '', datHostUsername: '' }
		}
	};
}

/// Empty typed credentials, each remembered by default.
function emptyCredentials(): ServerCredentials {
	const input = () => ({ value: '', remember: true });
	return {
		gamePassword: input(),
		remotePassword: input(),
		datHostPassword: input()
	};
}

/// What the unsaved-changes check compares: everything a save persists
/// except typed secret values. The tab binding (`location`) is just the
/// last-viewed tab, so it is normalized out; the remember choices stay in
/// because toggling them controls whether secrets persist.
type FormBaseline = {
	form: ProfileServerSettings;
	port: string;
	remotePort: string;
	remember: Record<keyof ServerCredentials, boolean>;
};

export function parsePort(value: string, label: string) {
	const parsed = Number(value);
	if (!Number.isInteger(parsed) || parsed < 1 || parsed > MAX_PORT)
		throw new Error(m.dedicatedServerDialog_portError({ label }));
	return parsed;
}

/// Gives each profile a form of its own, so choices, typed credentials, and
/// requests still in flight never reach the profile selected next.
export class ProfileServerForm {
	current = $derived.by(() => {
		void profiles.activeId;
		return new ServerFormState();
	});
}

/// All editable server settings, credentials-in-flight, and the
/// save/discard bookkeeping for the dedicated-server page. The form
/// fields are shared between the local and remote tabs; secret inputs
/// never persist. They exist only until a save or discard.
export class ServerFormState {
	form = $state<ProfileServerSettings>(defaultSettings());
	port = $state('');
	remotePort = $state(DEFAULT_SFTP_PORT);
	/// Typed credentials and their remember choices.
	credentials = $state<ServerCredentials>(emptyCredentials());
	savedCredentials = $state<SavedServerCredentials | null>(null);
	hasSavedSettings = $state(false);
	loadingSettings = $state(true);
	saving = $state(false);
	launching = $state(false);
	testing = $state(false);
	busy = $derived(this.saving || this.launching || this.testing);

	/// The last loaded or saved values; `null` until the first load.
	#baseline = $state.raw<FormBaseline | null>(null);
	#baselineJson = $derived(this.#baseline && JSON.stringify(this.#baseline));
	#live = $derived.by(
		(): FormBaseline => ({
			form: { ...this.form, location: 'local' },
			port: this.port,
			remotePort: this.remotePort,
			remember: {
				gamePassword: this.credentials.gamePassword.remember,
				remotePassword: this.credentials.remotePassword.remember,
				datHostPassword: this.credentials.datHostPassword.remember
			}
		})
	);
	secretsDirty = $derived(Object.values(this.credentials).some((input) => input.value !== ''));
	/// Transport-relevant form drift. A typed secret does not count, so
	/// the user can still preview and deploy with an unsaved credential.
	settingsChanged = $derived(
		this.#baselineJson !== null && JSON.stringify(this.#live) !== this.#baselineJson
	);
	dirty = $derived(this.settingsChanged || (this.#baseline !== null && this.secretsDirty));

	/// The saved settings decide whether the remote panels mount at all.
	/// Unsaved edits never enable or disable the status/deploy panel.
	remoteConfigured = $derived.by(() => {
		const saved = this.#baseline;
		if (!this.hasSavedSettings || !saved) return false;
		return saved.form.remote.transport.host.trim() !== '';
	});

	/// Whether the saved settings let Gale restart the server.
	canRestart = $derived(
		this.hasSavedSettings && this.#baseline?.form.remote.hostControl.provider === 'datHost'
	);

	/// Whether the remote password/passphrase field should show the
	/// "saved" marker for the currently selected authentication.
	remoteCredentialSaved = $derived.by(() => {
		const saved = this.savedCredentials;
		if (!saved) return false;
		const remote = this.form.remote.transport;
		if (remote.protocol === 'sftp') {
			if (remote.authentication === 'agent') return false;
			return remote.authentication === 'password' ? saved.sftpPassword : saved.sshKeyPassphrase;
		}
		return saved.ftpPassword;
	});

	async load() {
		try {
			const [value, credentials] = await Promise.all([
				api.profile.server.getSettings(),
				api.profile.server.getSavedCredentials().catch(() => null)
			]);
			this.hasSavedSettings = value !== null;
			this.form = value ?? defaultSettings();
			this.port = String(
				this.form.port || games.active?.dedicatedServer?.defaultPort || FALLBACK_SERVER_PORT
			);
			const transport = this.form.remote.transport;
			this.remotePort = String(
				transport.port || (transport.protocol === 'sftp' ? DEFAULT_SFTP_PORT : DEFAULT_FTP_PORT)
			);
			this.savedCredentials = credentials;
			this.clearSecrets();
			this.#commitBaseline();
		} finally {
			this.loadingSettings = false;
		}
	}

	clearSecrets() {
		for (const input of Object.values(this.credentials)) input.value = '';
	}

	/// Makes what the page shows now the saved state.
	#commitBaseline() {
		this.#baseline = $state.snapshot(this.#live);
	}

	async refreshSavedCredentials() {
		try {
			this.savedCredentials = await api.profile.server.getSavedCredentials();
		} catch {
			this.savedCredentials = null;
		}
	}

	remoteSettings(): RemoteServerSettings {
		const transport: TransportSettings = this.form.remote.transport;
		return {
			...this.form.remote,
			transport: {
				...transport,
				host: transport.host.trim(),
				port: parsePort(
					this.remotePort,
					transport.protocol === 'sftp'
						? m.dedicatedServerDialog_sshPort()
						: m.dedicatedServerDialog_ftpPort()
				),
				username: transport.username.trim(),
				serverDirectory: transport.serverDirectory.trim(),
				privateKeyPath: transport.privateKeyPath.trim()
			},
			hostControl: {
				...this.form.remote.hostControl,
				datHostServerId: this.form.remote.hostControl.datHostServerId.trim(),
				datHostUsername: this.form.remote.hostControl.datHostUsername.trim()
			}
		};
	}

	changeRemoteProtocol(value: RemoteProtocol) {
		const transport = this.form.remote.transport;
		if (
			(transport.protocol === 'sftp' && this.remotePort === DEFAULT_SFTP_PORT) ||
			(transport.protocol !== 'sftp' && this.remotePort === DEFAULT_FTP_PORT)
		) {
			this.remotePort = value === 'sftp' ? DEFAULT_SFTP_PORT : DEFAULT_FTP_PORT;
		}
		transport.protocol = value;
		transport.trustedHostKey = null;
		transport.trustedCertificate = null;
	}

	async choosePrivateKey() {
		const selected = await openDialog({
			title: m.dedicatedServerDialog_privateKeyTitle(),
			directory: false,
			multiple: false
		});
		if (typeof selected === 'string') this.form.remote.transport.privateKeyPath = selected;
	}

	settings(): ProfileServerSettings {
		return {
			...this.form,
			serverName: this.form.serverName.trim(),
			world: this.form.world.trim(),
			port: parsePort(this.port, m.dedicatedServerDialog_serverPort()),
			extraArgs: this.form.extraArgs.trim(),
			remote: this.remoteSettings()
		};
	}

	async checkedSettings() {
		try {
			return this.settings();
		} catch (error) {
			await message(error instanceof Error ? error.message : String(error));
			return null;
		}
	}

	async trustHost(fingerprint: string) {
		const accepted = await confirm(m.dedicatedServerDialog_trustMessage({ fingerprint }), {
			title: m.dedicatedServerDialog_trustTitle(),
			kind: 'warning'
		});
		if (accepted) this.form.remote.transport.trustedHostKey = fingerprint;
		return accepted;
	}

	async trustInvalidCertificate(fingerprint: string) {
		const accepted = await confirm(
			m.dedicatedServerDialog_certificateMessage({
				host: this.form.remote.transport.host.trim(),
				fingerprint
			}),
			{
				title: m.dedicatedServerDialog_certificateTitle(),
				kind: 'warning'
			}
		);
		if (accepted) this.form.remote.transport.trustedCertificate = fingerprint;
		return accepted;
	}

	async testConnection() {
		const current = await this.checkedSettings();
		if (!current) return;
		this.testing = true;
		try {
			const password = this.credentials.remotePassword.value;
			let result = await api.profile.server.testRemoteConnection(current.remote, password);
			if (result.status === 'hostKeyUntrusted') {
				if (!(await this.trustHost(result.fingerprint))) return;
				current.remote.transport.trustedHostKey = this.form.remote.transport.trustedHostKey;
				result = await api.profile.server.testRemoteConnection(current.remote, password);
			}
			if (result.status === 'certificateUntrusted') {
				if (!(await this.trustInvalidCertificate(result.fingerprint))) return;
				current.remote.transport.trustedCertificate = this.form.remote.transport.trustedCertificate;
				result = await api.profile.server.testRemoteConnection(current.remote, password);
			}
			if (result.status !== 'connected') return;
			const { host, protocol, trustedCertificate } = this.form.remote.transport;
			await message(
				!result.encrypted
					? m.dedicatedServerDialog_connectionPlain({ host })
					: protocol !== 'sftp' && trustedCertificate
						? m.dedicatedServerDialog_connectionEncrypted({ host })
						: m.dedicatedServerDialog_connectionSecure({ host }),
				{
					title: m.dedicatedServerDialog_connectionTitle(),
					kind: 'info'
				}
			);
		} finally {
			this.testing = false;
		}
	}

	async save() {
		const current = await this.checkedSettings();
		if (!current) return;
		this.saving = true;
		try {
			await api.profile.server.setSettings(current, $state.snapshot(this.credentials));
			this.form = current;
			this.hasSavedSettings = true;
			this.clearSecrets();
			await this.refreshSavedCredentials();
			this.#commitBaseline();
			pushInfoToast({ message: m.dedicatedServerDialog_saved() });
		} finally {
			this.saving = false;
		}
	}

	/// Restores the last loaded/saved values and clears typed credentials.
	/// The current tab survives. It is not a saved value anymore.
	discard() {
		this.clearSecrets();
		const saved = this.#baseline;
		if (!saved) return;
		// A copy, so later edits never reach the baseline.
		this.form = { ...structuredClone(saved.form), location: this.form.location };
		this.port = saved.port;
		this.remotePort = saved.remotePort;
		for (const key of Object.keys(saved.remember) as (keyof ServerCredentials)[]) {
			this.credentials[key].remember = saved.remember[key];
		}
	}

	async launch() {
		const current = await this.checkedSettings();
		if (!current) return;
		this.launching = true;
		try {
			const { value, remember } = this.credentials.gamePassword;
			await api.profile.server.launch(current, value, remember);
			pushInfoToast({ message: m.toolBar_launchServer_started() });
		} finally {
			this.launching = false;
		}
	}
}
