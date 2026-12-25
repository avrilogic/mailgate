<script lang="ts">
	import '../app.css';
	import { onMount } from 'svelte';
	import { Code, ConnectError } from '@connectrpc/connect';
	import { ModeWatcher } from 'mode-watcher';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import ChevronDown from '@lucide/svelte/icons/chevron-down';
	import CircleUser from '@lucide/svelte/icons/circle-user';
	import * as DropdownMenu from '#lib/components/ui/dropdown-menu/index.js';
	import { Button, buttonVariants } from '#lib/components/ui/button/index.js';
	import { Toaster } from '#lib/components/ui/sonner/index.js';
	import ThemePicker from '#lib/components/ThemePicker.svelte';
	import { accounts, drafts, errorText, reports } from '#lib/api.js';
	import { session } from '#lib/session.svelte.js';
	import { defaultTheme } from '#lib/themes.js';
	import { cn } from '#lib/utils.js';
	import Footer from '#lib/pages/Footer.svelte';
	import ReportDialog from '#lib/report/ReportDialog.svelte';
	import { live, Topic } from '#lib/live.svelte.js';
	import { DraftState } from '#lib/gen/mailgate/v1/draft_pb.js';
	import type { ReportTarget } from '#lib/gen/mailgate/v1/report_pb.js';

	let { children } = $props();

	// Pages that work without a session and without the app's frame.
	const signingIn = $derived(['/login', '/signup'].includes(page.url.pathname) || page.url.pathname.startsWith('/legal/'));
	let failed = $state('');

	async function load() {
		failed = '';
		try {
			await session.load();
		} catch (err) {
			// api.ts sends an unknown visitor to /login; anything else is shown.
			if (ConnectError.from(err).code !== Code.Unauthenticated) failed = errorText(err);
		}
	}

	let canReport = $state(false);
	let reportTargets = $state<ReportTarget[]>([]);
	let authorInfo = $state<string[]>([]);
	let reporting = $state(false);
	onMount(() => {
		if (!signingIn) load();
	});
	// How many drafts wait for approval, shown on Outbox and kept live.
	let waiting = $state(0);
	async function countWaiting() {
		try {
			waiting = (await drafts.listDrafts({ states: [DraftState.WAITING], pageSize: 100 })).drafts.length;
		} catch {
			// the badge is a courtesy
		}
	}
	$effect(() => {
		if (!session.me) return;
		live.start();
		countWaiting();
		return live.on(Topic.DRAFT, countWaiting);
	});
	$effect(() => {
		if (session.me)
			reports.getReportOptions({}).then(
				(o) => {
					canReport = o.enabled;
					reportTargets = o.targets;
					authorInfo = o.authorInfo;
				},
				() => {}
			);
	});

	const nav = $derived([
		{ href: '/', label: 'Mailboxes' },
		{ href: '/drafts', label: 'Outbox' },
		{ href: '/connections', label: 'Agents' },
		{ href: '/activity', label: 'Activity' }
	]);

	function active(href: string) {
		const p = page.url.pathname;
		return href === '/' ? p === '/' || p.startsWith('/mailboxes') : p.startsWith(href);
	}

	async function signOut() {
		try {
			await accounts.signOut({});
		} finally {
			await goto('/login');
			session.me = null;
		}
	}
</script>

<ModeWatcher {defaultTheme} disableHeadScriptInjection />
<Toaster richColors />

{#if signingIn}
	{@render children()}
	<Footer />
{:else if failed}
	<div class="grid min-h-screen place-content-center gap-4 p-8 text-center">
		<p class="text-muted-foreground">{failed}</p>
		<Button variant="outline" onclick={load}>Try again</Button>
	</div>
{:else if session.me}
	<div class="airmail" aria-hidden="true"></div>
	<header class="border-b bg-card">
		<!-- On a phone the pages get a row of their own; one row needs more than 360 px. -->
		<div class="mx-auto flex max-w-5xl flex-wrap items-center gap-x-3 gap-y-1 px-4 py-2 md:h-14 md:flex-nowrap md:gap-6 md:py-0">
			<a href="/" class="flex items-center gap-2 font-display text-[1.05rem] font-bold tracking-tight">
				<svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"
					><path d="M3 6h18v12H3z" /><path d="M3 6l9 7 9-7" /><path d="M15 3h6v3" class="text-stamp" stroke="currentColor" /></svg
				>mailgate</a
			>
			<nav class="order-last flex w-full items-center gap-1 text-sm md:order-none md:w-auto">
				{#each nav as n (n.href)}
					<a
						href={n.href}
						aria-current={active(n.href) ? 'page' : undefined}
						class={cn(
							'flex-auto rounded-md px-1 py-1.5 text-center md:flex-none md:px-3 transition-colors hover:bg-accent hover:text-accent-foreground',
							active(n.href) ? 'bg-accent font-medium text-accent-foreground' : 'text-muted-foreground'
						)}
						>{n.label}{#if n.href === '/drafts' && waiting}<span
								class="ml-1.5 font-mono text-xs font-medium text-stamp"
								>{waiting}</span
							>{/if}</a
					>
				{/each}
			</nav>
			<div class="ml-auto flex items-center gap-1">
				<ThemePicker />
				<DropdownMenu.Root>
					<DropdownMenu.Trigger class={buttonVariants({ variant: 'ghost', size: 'sm' })} aria-label="Account">
						<CircleUser class="sm:hidden" />
						<span class="hidden max-w-32 truncate sm:inline">{session.me.name}</span>
						<ChevronDown />
					</DropdownMenu.Trigger>
					<DropdownMenu.Content align="end" class="w-auto min-w-48">
						<div class="px-2 py-1.5 text-xs text-muted-foreground">{session.me.email}</div>
						<DropdownMenu.Separator />
						<DropdownMenu.Item onSelect={() => goto('/account')}>Account</DropdownMenu.Item>
						{#if session.me.isAdmin}
							<DropdownMenu.Separator />
							<DropdownMenu.Item onSelect={() => goto('/admin')}>Administration</DropdownMenu.Item>
						{/if}
						{#if canReport}
							<DropdownMenu.Item onSelect={() => (reporting = true)}>Report a problem</DropdownMenu.Item>
							<DropdownMenu.Item onSelect={() => goto('/reports')}>My reports</DropdownMenu.Item>
						{/if}
						<DropdownMenu.Item onSelect={signOut}>Sign out</DropdownMenu.Item>
					</DropdownMenu.Content>
				</DropdownMenu.Root>
			</div>
		</div>
	</header>
	<main class="mx-auto max-w-5xl px-4 py-6">
		{@render children()}
	</main>
	<Footer />
	<ReportDialog bind:open={reporting} targets={reportTargets} {authorInfo} />
{/if}
