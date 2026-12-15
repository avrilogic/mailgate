<script lang="ts">
	import { toast } from 'svelte-sonner';
	import * as Alert from '#lib/components/ui/alert/index.js';
	import { Badge } from '#lib/components/ui/badge/index.js';
	import { Button } from '#lib/components/ui/button/index.js';
	import * as Card from '#lib/components/ui/card/index.js';
	import { Checkbox } from '#lib/components/ui/checkbox/index.js';
	import * as Empty from '#lib/components/ui/empty/index.js';
	import { connections, errorText, isStale, mailboxes } from '#lib/api.js';
	import { live, Topic } from '#lib/live.svelte.js';
	import { when } from '#lib/format.js';
	import type { Connection } from '#lib/gen/mailgate/v1/connection_pb.js';
	import type { Mailbox } from '#lib/gen/mailgate/v1/mailbox_pb.js';

	let rows = $state<Connection[]>([]);
	let boxes = $state<Mailbox[]>([]);
	let loaded = $state(false);
	let error = $state('');

	async function load() {
		try {
			const [c, m] = await Promise.all([connections.listConnections({}), mailboxes.listMailboxes({})]);
			rows = c.connections;
			boxes = m.mailboxes;
			loaded = true;
		} catch (err) {
			error = errorText(err);
		}
	}
	$effect(() => {
		load();
	});
	$effect(() => live.on(Topic.CONNECTION, () => load()));

	const endpoint = $derived(`${location.origin}/mcp`);

	async function toggle(c: Connection, id: string, on: boolean) {
		const ids = on ? [...c.mailboxIds, id] : c.mailboxIds.filter((m) => m !== id);
		try {
			await connections.updateConnection({ id: c.id, version: c.version, name: c.name, mailboxIds: ids });
		} catch (err) {
			toast.error(errorText(err));
			if (!isStale(err)) return;
		}
		await load();
	}

	async function revoke(c: Connection) {
		try {
			await connections.revokeConnection({ id: c.id, version: c.version });
			toast.success(`${c.name} is disconnected.`);
		} catch (err) {
			toast.error(errorText(err));
		}
		await load();
	}
</script>

<svelte:head><title>Agents · mailgate</title></svelte:head>

<div class="mb-4"><h1 class="text-xl font-semibold tracking-tight">Agents</h1></div>

<Card.Root class="mb-6">
	<Card.Header>
		<Card.Title>Connect an agent</Card.Title>
		<Card.Description>
			In claude.ai: Settings → Connectors → Add custom connector, with this address and nothing else. In Claude Code:
			<code class="font-mono">claude mcp add --transport http mailgate {endpoint}</code>, then <code>/mcp</code>.
			You sign in here and choose its mailboxes.
		</Card.Description>
	</Card.Header>
	<Card.Content>
		<code class="rounded bg-muted px-2 py-1 font-mono text-sm">{endpoint}</code>
	</Card.Content>
</Card.Root>

{#if error}
	<Alert.Root variant="destructive" class="mb-4"><Alert.Description>{error}</Alert.Description></Alert.Root>
{/if}

<div class="grid gap-4">
	{#each rows as c (c.id)}
		<Card.Root class={c.revokedAt ? 'opacity-60' : ''}>
			<Card.Header>
				<Card.Title>{c.name}</Card.Title>
				<Card.Description>
					Connected {when(c.createdAt)} · last used {when(c.lastUsedAt) || 'never'}
					{#if c.revokedAt}· disconnected {when(c.revokedAt)}{/if}
				</Card.Description>
				<Card.Action>
					{#if c.revokedAt}
						<Badge variant="outline">Disconnected</Badge>
					{:else}
						<Button variant="outline" size="sm" onclick={() => revoke(c)}>Disconnect</Button>
					{/if}
				</Card.Action>
			</Card.Header>
			{#if !c.revokedAt}
				<Card.Content class="flex flex-wrap gap-4">
					{#each boxes as m (m.id)}
						<label class="flex items-center gap-2 text-sm">
							<Checkbox checked={c.mailboxIds.includes(m.id)} onCheckedChange={(v) => toggle(c, m.id, v === true)} />
							{m.settings?.name}
						</label>
					{:else}
						<p class="text-sm text-muted-foreground">No mailboxes yet.</p>
					{/each}
				</Card.Content>
			{/if}
		</Card.Root>
	{:else}
		{#if loaded}
			<Empty.Root class="border">
				<Empty.Header>
					<Empty.Title>No agent connected</Empty.Title>
					<Empty.Description>Connected agents appear here once you allowed them.</Empty.Description>
				</Empty.Header>
			</Empty.Root>
		{/if}
	{/each}
</div>
