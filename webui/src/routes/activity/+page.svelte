<script lang="ts">
	import * as Alert from '#lib/components/ui/alert/index.js';
	import { Badge } from '#lib/components/ui/badge/index.js';
	import { Button } from '#lib/components/ui/button/index.js';
	import * as Empty from '#lib/components/ui/empty/index.js';
	import * as Table from '#lib/components/ui/table/index.js';
	import { audit, connections, errorText, mailboxes } from '#lib/api.js';
	import { live, Topic } from '#lib/live.svelte.js';
	import { when } from '#lib/format.js';
	import { AuditOutcome, type AuditEntry } from '#lib/gen/mailgate/v1/audit_pb.js';

	let rows = $state<AuditEntry[]>([]);
	let next = $state('');
	let names = $state<Record<string, string>>({});
	let loaded = $state(false);
	let error = $state('');

	async function load(pageToken: string) {
		try {
			const r = await audit.listAudit({ pageToken });
			rows = pageToken ? [...rows, ...r.entries] : r.entries;
			next = r.nextPageToken;
			loaded = true;
		} catch (err) {
			error = errorText(err);
		}
	}
	async function loadNames() {
		const [c, m] = await Promise.all([connections.listConnections({}), mailboxes.listMailboxes({})]);
		const n: Record<string, string> = {};
		for (const x of c.connections) n[x.id] = x.name;
		for (const x of m.mailboxes) n[x.id] = x.settings?.name ?? '';
		names = n;
	}
	$effect(() => {
		load('');
		loadNames().catch(() => {});
	});
	// New entries come in at the top; pages already shown stay.
	$effect(() => live.on(Topic.AUDIT, () => load('')));

	const outcome: Record<number, { label: string; variant: 'outline' | 'secondary' | 'destructive' }> = {
		[AuditOutcome.OK]: { label: 'ok', variant: 'outline' },
		[AuditOutcome.REFUSED]: { label: 'refused', variant: 'secondary' },
		[AuditOutcome.ERROR]: { label: 'error', variant: 'destructive' }
	};
</script>

<svelte:head><title>Activity · mailgate</title></svelte:head>

<div class="mb-4"><h1 class="text-xl font-semibold tracking-tight">Activity</h1></div>

{#if error}
	<Alert.Root variant="destructive" class="mb-4"><Alert.Description>{error}</Alert.Description></Alert.Root>
{/if}

{#if rows.length}
	<div class="overflow-hidden rounded-lg border bg-card">
		<Table.Root>
			<Table.Header>
				<Table.Row>
					<Table.Head class="w-44">When</Table.Head>
					<Table.Head>Who</Table.Head>
					<Table.Head class="w-[40%]">What</Table.Head>
					<Table.Head class="hidden md:table-cell">Mailbox</Table.Head>
					<Table.Head class="w-24">Result</Table.Head>
				</Table.Row>
			</Table.Header>
			<Table.Body>
				{#each rows as e (e.id)}
					<Table.Row>
						<Table.Cell class="text-muted-foreground">{when(e.at)}</Table.Cell>
						<Table.Cell>{e.connectionId ? (names[e.connectionId] ?? 'Agent') : 'You'}</Table.Cell>
						<Table.Cell class="max-w-0">
							<span class="block truncate" title={e.object ? `${e.action} · ${e.object}` : e.action}
								><span class="font-mono text-sm">{e.action}</span
								>{#if e.object}<span class="text-sm text-muted-foreground"> · {e.object}</span>{/if}</span
							>
							{#if e.detail}<span class="block truncate text-sm text-muted-foreground" title={e.detail}>{e.detail}</span>{/if}
						</Table.Cell>
						<Table.Cell class="hidden max-w-0 truncate md:table-cell">{names[e.mailboxId] ?? ''}</Table.Cell>
						<Table.Cell><Badge variant={outcome[e.outcome]?.variant ?? 'outline'}>{outcome[e.outcome]?.label ?? ''}</Badge></Table.Cell>
					</Table.Row>
				{/each}
			</Table.Body>
		</Table.Root>
	</div>
	{#if next}
		<div class="mt-4 text-center"><Button variant="outline" onclick={() => load(next)}>Show more</Button></div>
	{/if}
{:else if loaded}
	<Empty.Root class="border">
		<Empty.Header>
			<Empty.Title>Nothing yet</Empty.Title>
			<Empty.Description>What agents do with your mail shows up here.</Empty.Description>
		</Empty.Header>
	</Empty.Root>
{/if}
