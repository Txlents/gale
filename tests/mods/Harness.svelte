<script lang="ts">
	import { Tooltip } from 'bits-ui';
	import type { Component } from 'svelte';

	let { page: Page }: { page: Component } = $props();
</script>

<Tooltip.Provider>
	<Page />
</Tooltip.Provider>
