<script lang="ts">
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import * as Alert from '#lib/components/ui/alert/index.js';
	import { Button } from '#lib/components/ui/button/index.js';
	import * as Card from '#lib/components/ui/card/index.js';
	import { Input } from '#lib/components/ui/input/index.js';
	import { Label } from '#lib/components/ui/label/index.js';
	import { accounts, errorText } from '#lib/api.js';
	import { session } from '#lib/session.svelte.js';

	const invitation = $derived(page.url.searchParams.get('invitation') ?? '');

	let email = $state('');
	let fixed = $state(false);
	let name = $state('');
	let password = $state('');
	let error = $state('');
	let busy = $state(false);
	let ready = $state(false);
	let google = $state(false);

	$effect(() => {
		(async () => {
			try {
				const o = await accounts.getSignInOptions({});
				google = o.google;
				if (invitation) {
					const c = await accounts.checkInvitation({ token: invitation });
					if (c.email) {
						email = c.email;
						fixed = true;
					}
				} else if (!o.openSignUp) {
					error = 'Signing up needs an invitation link.';
				}
			} catch (err) {
				error = errorText(err);
			} finally {
				ready = true;
			}
		})();
	});

	async function submit(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		error = '';
		try {
			session.me = (await accounts.signUp({ invitation, email, name, password })).account ?? null;
			await goto('/');
		} catch (err) {
			error = errorText(err);
		} finally {
			busy = false;
		}
	}
</script>

<svelte:head><title>Sign up · mailgate</title></svelte:head>

<main class="flex min-h-screen items-center justify-center p-4">
	<Card.Root class="w-full max-w-sm">
		<Card.Header>
			<Card.Title class="text-xl"><h1>Join mailgate</h1></Card.Title>
			<Card.Description>Let Claude read and write your mail, with you deciding what is sent.</Card.Description>
		</Card.Header>
		<Card.Content>
			{#if error}
				<Alert.Root variant="destructive" class="mb-4"><Alert.Description>{error}</Alert.Description></Alert.Root>
			{/if}
			{#if ready && (invitation || !error)}
				{#if google}
					<Button
						variant="outline"
						class="mb-4 w-full"
						href={`/auth/google/start?invitation=${encodeURIComponent(invitation)}`}>Sign up with Google</Button
					>
				{/if}
				<form class="grid gap-4" onsubmit={submit}>
					<div class="grid gap-2">
						<Label for="email">E-mail</Label>
						<Input id="email" type="email" autocomplete="username" required readonly={fixed} bind:value={email} />
					</div>
					<div class="grid gap-2">
						<Label for="name">Name</Label>
						<Input id="name" required maxlength={80} bind:value={name} />
					</div>
					<div class="grid gap-2">
						<Label for="password">Password (at least 12 characters)</Label>
						<Input id="password" type="password" required minlength={12} maxlength={200} bind:value={password} />
					</div>
					<Button type="submit" disabled={busy}>{busy ? 'Signing up…' : 'Sign up'}</Button>
				</form>
			{/if}
			<p class="mt-4 text-center text-sm text-muted-foreground">
				Have an account? <a class="underline" href="/login">Sign in</a>
			</p>
		</Card.Content>
	</Card.Root>
</main>
