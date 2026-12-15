<script lang="ts">
	import { onMount } from 'svelte';
	import { toast } from 'svelte-sonner';
	import { Badge } from '#lib/components/ui/badge/index.js';
	import { Button } from '#lib/components/ui/button/index.js';
	import * as Card from '#lib/components/ui/card/index.js';
	import { Input } from '#lib/components/ui/input/index.js';
	import * as Table from '#lib/components/ui/table/index.js';
	import { accounts, errorText } from '#lib/api.js';
	import { when } from '#lib/format.js';
	import type { Invitation } from '#lib/gen/mailgate/v1/account_pb.js';

	let rows = $state<Invitation[]>([]);
	let email = $state('');
	let link = $state('');
	let busy = $state(false);

	async function load() {
		try {
			rows = (await accounts.listInvitations({})).invitations;
		} catch (err) {
			toast.error(errorText(err));
		}
	}
	onMount(load);

	async function create(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		try {
			const r = await accounts.createInvitation({ email });
			link = location.origin + r.link;
			email = '';
			await load();
		} catch (err) {
			toast.error(errorText(err));
		} finally {
			busy = false;
		}
	}

	async function revoke(id: string) {
		try {
			await accounts.revokeInvitation({ id });
			await load();
		} catch (err) {
			toast.error(errorText(err));
		}
	}

	async function copy() {
		await navigator.clipboard.writeText(link);
		toast.success('Link copied.');
	}
</script>

<Card.Root class="mt-8">
	<Card.Header>
		<Card.Title>Invitations</Card.Title>
		<Card.Description>A link lets one person sign up within 14 days. It is shown once.</Card.Description>
	</Card.Header>
	<Card.Content class="grid gap-4">
		<form class="flex flex-wrap gap-2" onsubmit={create}>
			<Input class="max-w-xs" type="email" bind:value={email} placeholder="For one address (optional)" aria-label="E-mail" />
			<Button type="submit" disabled={busy}>Create link</Button>
		</form>
		{#if link}
			<div class="flex flex-wrap items-center gap-2 rounded-md bg-muted p-3">
				<code class="grow break-all font-mono text-sm">{link}</code>
				<Button size="sm" variant="outline" onclick={copy}>Copy</Button>
			</div>
		{/if}
		{#if rows.length}
			<Table.Root>
				<Table.Header>
					<Table.Row>
						<Table.Head>For</Table.Head>
						<Table.Head>Created</Table.Head>
						<Table.Head>State</Table.Head>
						<Table.Head></Table.Head>
					</Table.Row>
				</Table.Header>
				<Table.Body>
					{#each rows as i (i.id)}
						<Table.Row>
							<Table.Cell>{i.email || 'anybody'}</Table.Cell>
							<Table.Cell class="text-muted-foreground">{when(i.createdAt)}</Table.Cell>
							<Table.Cell>
								{#if i.usedAt}<Badge variant="outline">used {when(i.usedAt)}</Badge>
								{:else}<Badge variant="secondary">open until {when(i.expiresAt)}</Badge>{/if}
							</Table.Cell>
							<Table.Cell class="text-right">
								{#if !i.usedAt}<Button size="sm" variant="ghost" onclick={() => revoke(i.id)}>Revoke</Button>{/if}
							</Table.Cell>
						</Table.Row>
					{/each}
				</Table.Body>
			</Table.Root>
		{/if}
	</Card.Content>
</Card.Root>
