<script lang="ts">
	import { page } from '$app/state';
	import * as Alert from '#lib/components/ui/alert/index.js';
	import { session } from '#lib/session.svelte.js';
	import { cn } from '#lib/utils.js';

	let { children } = $props();

	const tabs = [
		{ href: '/admin', label: 'Platform' },
		{ href: '/admin/attachments', label: 'Attachments' },
		{ href: '/admin/accounts', label: 'Accounts' },
		{ href: '/admin/invitations', label: 'Invitations' }
	];
	const current = $derived(page.url.pathname);
</script>

<div class="mb-6">
	<h1 class="text-xl font-semibold tracking-tight">Administration</h1>
	<p class="text-sm text-muted-foreground">How this installation is set up, and who may use it.</p>
</div>

{#if !session.me?.isAdmin}
	<Alert.Root variant="destructive"><Alert.Description>Only admins can see this.</Alert.Description></Alert.Root>
{:else}
	<div class="flex flex-wrap gap-8">
		<nav class="flex w-full flex-row flex-wrap gap-1 text-sm sm:w-44 sm:flex-col" aria-label="Administration">
			{#each tabs as t (t.href)}
				<a
					href={t.href}
					aria-current={current === t.href ? 'page' : undefined}
					class={cn(
						'rounded-md px-3 py-2 transition-colors hover:bg-accent',
						current === t.href ? 'bg-accent font-medium text-accent-foreground' : 'text-muted-foreground'
					)}>{t.label}</a
				>
			{/each}
		</nav>
		<div class="min-w-0 flex-[999_1_560px]">{@render children()}</div>
	</div>
{/if}
