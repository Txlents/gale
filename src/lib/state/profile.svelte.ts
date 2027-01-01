import * as api from '$lib/api';
import type { ProfileInfo, ManagedGameInfo } from '$lib/types';
import auth from './auth.svelte';
import server from './server.svelte';

class ProfilesState {
	list: ProfileInfo[] = $state([]);
	activeId: number | null = $state(null);

	active: ProfileInfo | null = $derived(
		this.list.find((profile) => profile.id === this.activeId) ?? null
	);
	serverLocked = $derived(this.active !== null && server.isProfileLocked(this.active.id));

	activeLocked = $derived.by(() => {
		if (this.active === null) return false;
		if (this.serverLocked) return true;
		if (this.active.sync === null) return false;
		if (auth.user === null) return true;

		return this.active.sync.owner.discordId != auth.user.discordId;
	});

	/// Whether new mods can't be added. A synced profile can allow mods next
	/// to the published ones, but a running server never does.
	activeInstallLocked = $derived(
		this.activeLocked && (this.serverLocked || !this.active?.sync?.preserveExtras)
	);

	/// Whether the user can't change this installed mod. In a synced profile
	/// that allows extra mods, only the published ones are locked. `ident` is
	/// `author-name`, with or without a version.
	isModLocked = (ident: string) => {
		if (!this.activeLocked) return false;
		if (this.activeInstallLocked) return true;

		const published = this.active?.sync?.syncedMods;
		return published?.some((name) => ident === name || ident.startsWith(`${name}-`)) ?? true;
	};

	update = async (info: ManagedGameInfo) => {
		this.list = info.profiles;
		this.activeId = info.activeId;
	};

	updateOne = async (info: ProfileInfo) => {
		const index = this.list.findIndex((profile) => profile.id == info.id);
		if (index === -1) {
			this.list.push(info);
		} else {
			this.list[index] = info;
		}
	};

	refresh = async () => {
		const info = await api.profile.getInfo();
		profiles.update(info);
	};

	setActive = async (index: number) => {
		await api.profile.setActive(index);
	};
}

const profiles = new ProfilesState();

profiles.refresh();

export default profiles;
