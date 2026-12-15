<script lang="ts">
	import * as Alert from '#lib/components/ui/alert/index.js';
	import { Badge } from '#lib/components/ui/badge/index.js';
	import * as Card from '#lib/components/ui/card/index.js';
	import * as Empty from '#lib/components/ui/empty/index.js';
	import { errorText, reports } from '#lib/api.js';
	import { live, Topic } from '#lib/live.svelte.js';
	import { when } from '#lib/format.js';
	import { ReportTarget, type SentReport } from '#lib/gen/mailgate/v1/report_pb.js';

	let rows = $state<SentReport[]>([]);
	let loaded = $state(false);
	let error = $state('');

	async function load() {
		try {
			rows = (await reports.listMyReports({})).reports;
			loaded = true;
		} catch (err) {
			error = errorText(err);
		}
	}
	$effect(() => {
		load();
	});
	$effect(() => live.on(Topic.REPORT, () => load()));

	const look: Record<string, { label: string; class: string }> = {
		new: { label: 'Received', class: '' },
		open: { label: 'Being looked at', class: 'border-amber-500 text-amber-600' },
		done: { label: 'Done', class: 'border-emerald-500 text-emerald-600' },
		declined: { label: 'Declined', class: 'text-muted-foreground' },
		deleted: { label: 'Removed', class: 'text-muted-foreground' }
	};
</script>

<svelte:head><title>My reports · mailgate</title></svelte:head>

<div class="mb-4"><h1 class="text-xl font-semibold tracking-tight">My reports</h1></div>

{#if error}
	<Alert.Root variant="destructive" class="mb-4"><Alert.Description>{error}</Alert.Description></Alert.Root>
{/if}

<div class="grid gap-4">
	{#each rows as r (r.id)}
		<Card.Root>
			<Card.Header>
				<Card.Title>{r.title}</Card.Title>
				<Card.Description>
					#{r.number} · {r.target === ReportTarget.AUTHOR ? 'to the author of mailgate' : 'to the people who run this installation'}
					· {when(r.createdAt)}
				</Card.Description>
				<Card.Action><Badge variant="outline" class={look[r.status]?.class}>{look[r.status]?.label ?? r.status}</Badge></Card.Action>
			</Card.Header>
			{#if r.replies.length || r.issueUrl}
				<Card.Content class="grid gap-3">
					{#each r.replies as p, i (i)}
						<div class="rounded-md bg-muted p-3 text-sm">
							<div class="mb-1 text-xs text-muted-foreground">{p.author || 'Answer'} · {when(p.at)}</div>
							<p class="m-0 whitespace-pre-wrap">{p.text}</p>
						</div>
					{/each}
					{#if r.issueUrl}
						<a class="text-sm underline" href={r.issueUrl} target="_blank" rel="noreferrer">Issue in the tracker</a>
					{/if}
				</Card.Content>
			{/if}
		</Card.Root>
	{:else}
		{#if loaded}
			<Empty.Root class="border">
				<Empty.Header>
					<Empty.Title>No reports yet</Empty.Title>
					<Empty.Description>What you send with “Report a problem” shows up here, with the answers you get.</Empty.Description>
				</Empty.Header>
			</Empty.Root>
		{/if}
	{/each}
</div>
