<script lang="ts">
	import { page } from '$app/state';
	import * as Alert from '#lib/components/ui/alert/index.js';
	import { Button } from '#lib/components/ui/button/index.js';
	import * as Card from '#lib/components/ui/card/index.js';
	import { Checkbox } from '#lib/components/ui/checkbox/index.js';
	import { connections, errorText, mailboxes } from '#lib/api.js';
	import type { GetAuthorizationRequestResponse } from '#lib/gen/mailgate/v1/connection_pb.js';
	import type { Mailbox } from '#lib/gen/mailgate/v1/mailbox_pb.js';
	import { level } from '#lib/mailbox/mailbox.js';

	const id = $derived(page.url.searchParams.get('request') ?? '');

	let request = $state<GetAuthorizationRequestResponse | null>(null);
	let boxes = $state<Mailbox[]>([]);
	let chosen = $state<string[]>([]);
	let error = $state('');
	let busy = $state(false);

	async function load(id: string) {
		try {
			const [r, m] = await Promise.all([connections.getAuthorizationRequest({ id }), mailboxes.listMailboxes({})]);
			request = r;
			boxes = m.mailboxes;
			chosen = r.existing ? [...r.existing.mailboxIds] : boxes.length === 1 ? [boxes[0].id] : [];
		} catch (err) {
			error = errorText(err);
		}
	}
	$effect(() => {
		if (id) load(id);
		else error = 'The link has no request. Start connecting again in the application.';
	});

	function toggle(id: string, on: boolean) {
		chosen = on ? [...chosen, id] : chosen.filter((c) => c !== id);
	}

	async function decide(allow: boolean) {
		busy = true;
		try {
			const r = await connections.decideAuthorization({ id, allow, mailboxIds: chosen });
			location.href = r.redirectUrl;
		} catch (err) {
			error = errorText(err);
			busy = false;
		}
	}
</script>

<svelte:head><title>Connect an agent · mailgate</title></svelte:head>

<div class="mx-auto max-w-lg">
	{#if error}
		<Alert.Root variant="destructive"><Alert.Description>{error}</Alert.Description></Alert.Root>
	{:else if request}
		<Card.Root>
			<Card.Header>
				<Card.Title class="text-lg"><h1>{request.clientName} wants to use your mail</h1></Card.Title>
				<Card.Description>
					It will come back to <span class="font-mono">{request.redirectHost}</span>. Choose the mailboxes it may
					use. What it may do in each is the mailbox's send level; every action is logged under Activity.
				</Card.Description>
			</Card.Header>
			<Card.Content class="grid gap-2">
				{#each boxes as m (m.id)}
					<label class="flex items-center gap-3 rounded-md border p-3">
						<Checkbox checked={chosen.includes(m.id)} onCheckedChange={(v) => toggle(m.id, v === true)} />
						<span class="grow">
							<span class="font-medium">{m.settings?.name}</span>
							<span class="block text-sm text-muted-foreground">{m.settings?.address}</span>
						</span>
						<span class="text-sm text-muted-foreground">{level(m.settings!.sendLevel).label}</span>
					</label>
				{:else}
					<p class="text-sm text-muted-foreground">
						You have no mailbox yet. You can allow the connection now and add mailboxes to it later under Agents.
					</p>
				{/each}
			</Card.Content>
			<Card.Footer class="flex justify-end gap-2">
				<Button variant="outline" disabled={busy} onclick={() => decide(false)}>Deny</Button>
				<Button disabled={busy} onclick={() => decide(true)}>Allow</Button>
			</Card.Footer>
		</Card.Root>
	{/if}
</div>
