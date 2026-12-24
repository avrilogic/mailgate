<script lang="ts">
	import { page } from '$app/state';
	import { toast } from 'svelte-sonner';
	import * as Alert from '#lib/components/ui/alert/index.js';
	import { Button } from '#lib/components/ui/button/index.js';
	import * as Card from '#lib/components/ui/card/index.js';
	import { Checkbox } from '#lib/components/ui/checkbox/index.js';
	import { Input } from '#lib/components/ui/input/index.js';
	import { Label } from '#lib/components/ui/label/index.js';
	import { googleError } from '#lib/account/google.js';
	import { accounts, errorText } from '#lib/api.js';
	import Notifications from '#lib/push/Notifications.svelte';
	import Appearance from '#lib/components/Appearance.svelte';

	let current = $state('');
	let next = $state('');
	let endConnections = $state(false);
	let busy = $state(false);
	let google = $state({ email: '', hasPassword: true });
	let googleOn = $state(false);
	const error = $derived(googleError(page.url.searchParams.get('error')));

	async function load() {
		try {
			const [g, o] = await Promise.all([accounts.getGoogleLink({}), accounts.getSignInOptions({})]);
			google = g;
			googleOn = o.google;
		} catch (err) {
			toast.error(errorText(err));
		}
	}
	$effect(() => {
		load();
	});

	async function submit(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		try {
			await accounts.changePassword({ currentPassword: current, newPassword: next, endConnections });
			toast.success(`Password saved; other browsers are signed out${endConnections ? ' and apps disconnected' : ''}`);
			current = next = '';
			endConnections = false;
			await load();
		} catch (err) {
			toast.error(errorText(err));
		} finally {
			busy = false;
		}
	}

	async function unlink() {
		try {
			await accounts.unlinkGoogle({});
			toast.success('Google is unlinked.');
			await load();
		} catch (err) {
			toast.error(errorText(err));
		}
	}
</script>

<svelte:head><title>Account · mailgate</title></svelte:head>

<h1 class="mb-4 text-xl font-semibold tracking-tight">Account</h1>

<div class="grid max-w-xl gap-6">
	{#if error}
		<Alert.Root variant="destructive"><Alert.Description>{error}</Alert.Description></Alert.Root>
	{/if}
	<Card.Root>
		<Card.Header>
			<Card.Title><h2>{google.hasPassword ? 'Change password' : 'Set a password'}</h2></Card.Title>
			<Card.Description>Every other browser is signed out.</Card.Description>
		</Card.Header>
		<Card.Content>
			<form class="grid gap-4" onsubmit={submit}>
				{#if google.hasPassword}
					<div class="grid gap-2">
						<Label for="current">Current password</Label>
						<Input id="current" type="password" autocomplete="current-password" required bind:value={current} />
					</div>
				{/if}
				<div class="grid gap-2">
					<Label for="next">New password (at least 12 characters)</Label>
					<Input id="next" type="password" required minlength={12} maxlength={200} bind:value={next} />
				</div>
				<div class="flex items-start gap-2">
					<Checkbox id="end-connections" class="mt-0.5" bind:checked={endConnections} aria-describedby="end-connections-hint" />
					<div class="grid gap-1">
						<Label for="end-connections">Also end connections of apps</Label>
						<p id="end-connections-hint" class="text-sm text-muted-foreground">
							Agents such as Claude must connect again. Otherwise they keep their access.
						</p>
					</div>
				</div>
				<Button type="submit" class="justify-self-start" disabled={busy}>Save password</Button>
			</form>
		</Card.Content>
	</Card.Root>

	<Appearance />
	<Notifications />

	{#if googleOn || google.email}
		<Card.Root>
			<Card.Header>
				<Card.Title>Google</Card.Title>
				<Card.Description>
					{google.email ? `Linked to ${google.email}. You can sign in with Google.` : 'Link a Google account to sign in with it.'}
				</Card.Description>
			</Card.Header>
			<Card.Content>
				{#if google.email}
					<Button variant="outline" onclick={unlink} disabled={!google.hasPassword}>Unlink</Button>
					{#if !google.hasPassword}
						<p class="mt-2 text-sm text-muted-foreground">Set a password first, or you could not sign in any more.</p>
					{/if}
				{:else}
					<Button variant="outline" href="/auth/google/start?link=1">Link Google account</Button>
				{/if}
			</Card.Content>
		</Card.Root>
	{/if}
</div>
