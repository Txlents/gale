<script lang="ts">
	import ServerPage from '$lib/components/server/ServerPage.svelte';
	import { ProfileServerForm } from '$lib/components/server/serverForm.svelte';
	import { goto, beforeNavigate } from '$app/navigation';
	import games from '$lib/state/game.svelte';
	import { m } from '$lib/paraglide/messages';
	import { confirm } from '@tauri-apps/plugin-dialog';

	const forms = new ProfileServerForm();

	$effect(() => {
		if (games.active && !games.active.dedicatedServer) {
			void goto('/');
		}
	});

	beforeNavigate((navigation) => {
		const form = forms.current;
		if (!form.dirty || navigation.to === null) return;
		navigation.cancel();
		void confirm(m.serverPage_unsavedChangesConfirm(), {
			title: m.serverPage_unsavedChanges(),
			kind: 'warning'
		}).then(async (accepted) => {
			if (!accepted || navigation.to === null) return;
			form.discard();
			await goto(navigation.to.url);
		});
	});
</script>

<div class="relative flex w-full flex-col overflow-hidden">
	<ServerPage form={forms.current} />
</div>
