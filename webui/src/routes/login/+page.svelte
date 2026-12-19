<script lang="ts">
	import { goto } from '$app/navigation';
	import { match } from '$app/paths';
	import { page } from '$app/state';
	import * as Alert from '#lib/components/ui/alert/index.js';
	import { Button } from '#lib/components/ui/button/index.js';
	import * as Card from '#lib/components/ui/card/index.js';
	import { Input } from '#lib/components/ui/input/index.js';
	import { Label } from '#lib/components/ui/label/index.js';
	import { googleError } from '#lib/account/google.js';
	import { accounts, errorText } from '#lib/api.js';
	import { session } from '#lib/session.svelte.js';

	let email = $state('');
	let password = $state('');
	let error = $state(googleError(page.url.searchParams.get('error')));
	let busy = $state(false);
	let options = $state({ google: false, openSignUp: false });

	$effect(() => {
		accounts.getSignInOptions({}).then(
			(o) => (options = o),
			() => {}
		);
	});
	const next = $derived(page.url.searchParams.get('next') ?? '/');

	async function submit(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		error = '';
		try {
			session.me = (await accounts.signIn({ email, password })).account ?? null;
			// Only pages of this app: goto() refuses any other path.
			const known = next.startsWith('/') && !next.startsWith('//') && (await match(next));
			await goto(known ? next : '/');
		} catch (err) {
			error = errorText(err);
		} finally {
			busy = false;
		}
	}
</script>

<svelte:head><title>Sign in · mailgate</title></svelte:head>

<main class="flex min-h-screen items-center justify-center p-4">
	<Card.Root class="w-full max-w-sm">
		<Card.Header>
			<Card.Title class="text-xl"><h1>mailgate</h1></Card.Title>
			<Card.Description>Sign in to continue.</Card.Description>
		</Card.Header>
		<Card.Content>
			<form class="grid gap-4" onsubmit={submit}>
				{#if error}
					<Alert.Root variant="destructive"><Alert.Description>{error}</Alert.Description></Alert.Root>
				{/if}
				<!-- The only fields a password manager may fill (no-fill.ts). -->
				<div class="grid gap-2">
					<Label for="email">E-mail</Label>
					<Input id="email" type="email" autocomplete="username" required bind:value={email} />
				</div>
				<div class="grid gap-2">
					<Label for="password">Password</Label>
					<Input id="password" type="password" autocomplete="current-password" required bind:value={password} />
				</div>
				<Button type="submit" disabled={busy}>{busy ? 'Signing in…' : 'Sign in'}</Button>
			</form>
			{#if options.google}
				<div class="my-4 flex items-center gap-3 text-xs text-muted-foreground">
					<span class="h-px grow bg-border"></span>or<span class="h-px grow bg-border"></span>
				</div>
				<Button variant="outline" class="w-full" href={`/auth/google/start?next=${encodeURIComponent(next)}`}>
					Sign in with Google
				</Button>
			{/if}
			{#if options.openSignUp}
				<p class="mt-4 text-center text-sm text-muted-foreground">
					No account yet? <a class="underline" href="/signup">Sign up</a>
				</p>
			{/if}
		</Card.Content>
	</Card.Root>
</main>
