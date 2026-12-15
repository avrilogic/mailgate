<script lang="ts">
	import Plus from '@lucide/svelte/icons/plus';
	import * as Alert from '#lib/components/ui/alert/index.js';
	import { Badge } from '#lib/components/ui/badge/index.js';
	import { Button } from '#lib/components/ui/button/index.js';
	import * as Empty from '#lib/components/ui/empty/index.js';
	import * as Table from '#lib/components/ui/table/index.js';
	import { errorText, mailboxes } from '#lib/api.js';
	import { live, Topic } from '#lib/live.svelte.js';
	import type { Mailbox } from '#lib/gen/mailgate/v1/mailbox_pb.js';
	import { level } from '#lib/mailbox/mailbox.js';

	let rows = $state<Mailbox[]>([]);
	let loaded = $state(false);
	let error = $state('');

	async function load() {
		try {
			rows = (await mailboxes.listMailboxes({})).mailboxes;
			loaded = true;
		} catch (err) {
			error = errorText(err);
		}
	}
	$effect(() => {
		load();
	});
	$effect(() => live.on(Topic.MAILBOX, () => load()));
</script>

<svelte:head><title>Mailboxes · mailgate</title></svelte:head>

<div class="mb-4 flex flex-wrap items-center gap-3">
	<h1 class="mr-auto text-xl font-semibold tracking-tight">Mailboxes</h1>
	<Button href="/mailboxes/new"><Plus /> Add mailbox</Button>
</div>

{#if error}
	<Alert.Root variant="destructive" class="mb-4"><Alert.Description>{error}</Alert.Description></Alert.Root>
{/if}

{#if rows.length}
	<div class="overflow-hidden rounded-lg border bg-card">
		<Table.Root>
			<Table.Header>
				<Table.Row>
					<Table.Head>Name</Table.Head>
					<Table.Head class="hidden sm:table-cell">Address</Table.Head>
					<Table.Head class="w-48">Agents may</Table.Head>
				</Table.Row>
			</Table.Header>
			<Table.Body>
				{#each rows as m (m.id)}
					<Table.Row>
						<Table.Cell class="max-w-0 truncate font-medium">
							<a class="hover:underline" href="/mailboxes/{m.id}">{m.settings?.name}</a>
							{#if m.checkError}
								<Badge variant="destructive" class="ml-2">Login fails</Badge>
							{/if}
						</Table.Cell>
						<Table.Cell class="hidden text-muted-foreground sm:table-cell">{m.settings?.address}</Table.Cell>
						<Table.Cell><Badge variant="outline">{level(m.settings!.sendLevel).label}</Badge></Table.Cell>
					</Table.Row>
				{/each}
			</Table.Body>
		</Table.Root>
	</div>
{:else if loaded}
	<Empty.Root class="border">
		<Empty.Header>
			<Empty.Title>No mailbox yet</Empty.Title>
			<Empty.Description>
				Add a mailbox with an app password. Then connect Claude under Agents with the address
				<code class="font-mono">{location.origin}/mcp</code>.
			</Empty.Description>
		</Empty.Header>
		<Empty.Content><Button href="/mailboxes/new"><Plus /> Add mailbox</Button></Empty.Content>
	</Empty.Root>
{/if}
