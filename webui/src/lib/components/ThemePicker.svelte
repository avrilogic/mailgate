<script lang="ts">
	// Light or dark at one click; theme and "like the system" are under Account.
	import { mode, setMode } from 'mode-watcher';
	import Moon from '@lucide/svelte/icons/moon';
	import Sun from '@lucide/svelte/icons/sun';
	import { Button } from '#lib/components/ui/button/index.js';

	const dark = $derived(mode.current === 'dark');
</script>

<Button
	variant="ghost"
	size="icon-sm"
	aria-label={dark ? 'Switch to light' : 'Switch to dark'}
	title={dark ? 'Switch to light' : 'Switch to dark'}
	onclick={() => setMode(dark ? 'light' : 'dark')}
>
	{#if dark}<Sun />{:else}<Moon />{/if}
</Button>
