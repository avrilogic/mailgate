<script lang="ts">
	import { toast } from 'svelte-sonner';
	import * as Alert from '#lib/components/ui/alert/index.js';
	import { cn } from '#lib/utils.js';
	import { Badge } from '#lib/components/ui/badge/index.js';
	import { Button } from '#lib/components/ui/button/index.js';
	import * as Card from '#lib/components/ui/card/index.js';
	import * as Dialog from '#lib/components/ui/dialog/index.js';
	import * as Empty from '#lib/components/ui/empty/index.js';
	import * as Table from '#lib/components/ui/table/index.js';
	import { Textarea } from '#lib/components/ui/textarea/index.js';
	import { connections, drafts, errorText, isStale, mailboxes } from '#lib/api.js';
	import { live, Topic } from '#lib/live.svelte.js';
	import { day, size, when } from '#lib/format.js';
	import { DraftState, type Draft, type DraftAttachment } from '#lib/gen/mailgate/v1/draft_pb.js';

	let waiting = $state<Draft[]>([]);
	let others = $state<Draft[]>([]);
	let next = $state('');
	let names = $state<Record<string, string>>({});
	let loaded = $state(false);
	let error = $state('');
	let busy = $state('');

	const others_ = [
		DraftState.DRAFT,
		DraftState.APPROVED,
		DraftState.SENDING,
		DraftState.SENT,
		DraftState.REJECTED,
		DraftState.FAILED
	];

	async function load(pageToken = '') {
		try {
			const [w, o] = await Promise.all([
				pageToken ? Promise.resolve(null) : drafts.listDrafts({ states: [DraftState.WAITING], pageSize: 100 }),
				drafts.listDrafts({ states: others_, pageToken })
			]);
			if (w) waiting = w.drafts;
			others = pageToken ? [...others, ...o.drafts] : o.drafts;
			next = o.nextPageToken;
			loaded = true;
			error = '';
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
		load();
		loadNames().catch(() => {});
	});
	$effect(() => live.on(Topic.DRAFT, () => load()));

	const look: Record<number, { label: string; class: string }> = {
		[DraftState.DRAFT]: { label: 'Draft', class: '' },
		[DraftState.WAITING]: { label: 'Waiting', class: 'border-amber-500 text-amber-600' },
		[DraftState.APPROVED]: { label: 'Approved', class: '' },
		[DraftState.SENDING]: { label: 'Sending', class: '' },
		[DraftState.SENT]: { label: 'Sent', class: 'border-emerald-500 text-emerald-600' },
		[DraftState.REJECTED]: { label: 'Rejected', class: 'text-muted-foreground' },
		[DraftState.FAILED]: { label: 'Failed', class: 'border-destructive text-destructive' }
	};

	async function act(d: Draft, what: 'approve' | 'retry' | 'delete') {
		busy = d.id;
		try {
			if (what === 'approve') {
				const r = await drafts.approveDraft({ id: d.id, version: d.version });
				if (r.draft?.state === DraftState.SENT) toast.success(`Sent: ${d.subject || '(no subject)'}`);
				else toast.error(`Not sent: ${r.draft?.lastError}`);
			} else if (what === 'retry') {
				const r = await drafts.retryDraft({ id: d.id, version: d.version });
				if (r.draft?.state === DraftState.SENT) toast.success('Sent.');
				else toast.error(`Not sent: ${r.draft?.lastError}`);
			} else {
				await drafts.deleteDraft({ id: d.id, version: d.version });
				toast.success('Deleted.');
			}
		} catch (err) {
			toast.error(isStale(err) ? 'The agent changed this draft in the meantime. Look at it again.' : errorText(err));
		} finally {
			busy = '';
		}
		await load();
	}

	let rejecting = $state<Draft | null>(null);
	let note = $state('');
	async function reject(e: SubmitEvent) {
		e.preventDefault();
		const d = rejecting!;
		busy = d.id;
		try {
			await drafts.rejectDraft({ id: d.id, version: d.version, note });
			toast.success('Rejected. The agent sees your note.');
			rejecting = null;
			note = '';
		} catch (err) {
			toast.error(errorText(err));
		} finally {
			busy = '';
		}
		await load();
	}

	// The HTML version as the recipient will see it: no scripts, nothing
	// loaded from elsewhere (images by URL stay blank, which also keeps
	// trackers out).
	function preview(html: string) {
		return `<!doctype html><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data:"><base target="_blank">${html}`;
	}
	let showHtml = $state<Record<string, boolean>>({});

	/** What became of a file that went out as a link. */
	function linkState(a: DraftAttachment) {
		const l = a.link!;
		const times = l.downloads === 0 ? 'not downloaded yet' : l.downloads === 1 ? 'downloaded once' : `downloaded ${l.downloads} times`;
		const until = l.available ? `link until ${day(l.lastDay)}` : l.endedAt ? 'no longer shared' : `link expired on ${day(l.lastDay)}`;
		return `${until}, ${times}`;
	}

	let ending = $state<{ draft: Draft; file: DraftAttachment } | null>(null);
	async function stopSharing(e: SubmitEvent) {
		e.preventDefault();
		const { draft, file } = ending!;
		busy = draft.id;
		try {
			await drafts.stopSharing({ draftId: draft.id, attachmentId: file.id });
			toast.success('The link no longer works.');
			ending = null;
		} catch (err) {
			toast.error(errorText(err));
		} finally {
			busy = '';
		}
		await load();
	}

	// The file opens in a new tab or downloads, as the browser decides.
	async function openFile(d: Draft, id: string) {
		try {
			const r = await drafts.getDraftAttachment({ draftId: d.id, attachmentId: id });
			const url = URL.createObjectURL(new Blob([new Uint8Array(r.data)], { type: r.attachment?.type || 'application/octet-stream' }));
			const a = document.createElement('a');
			a.href = url;
			a.download = r.attachment?.name ?? 'attachment';
			a.click();
			setTimeout(() => URL.revokeObjectURL(url), 60000);
		} catch (err) {
			toast.error(errorText(err));
		}
	}

	function who(d: Draft) {
		return d.connectionId ? (names[d.connectionId] ?? 'An agent') : 'You';
	}
</script>

<svelte:head><title>Outbox · mailgate</title></svelte:head>

<div class="mb-4 flex items-center gap-3">
	<h1 class="mr-auto text-xl font-semibold tracking-tight">Outbox</h1>
	<Button variant="outline" onclick={() => load()}>Refresh</Button>
</div>

{#if error}
	<Alert.Root variant="destructive" class="mb-4"><Alert.Description>{error}</Alert.Description></Alert.Root>
{/if}

{#if waiting.length}
	<h2 class="mb-2 text-sm font-medium text-muted-foreground">Waiting for your approval</h2>
	<div class="mb-8 grid gap-4">
		{#each waiting as d (d.id)}
			<Card.Root class="relative">
				<div
					class="pointer-events-none absolute top-4 right-4 hidden h-16 w-14 flex-col items-center justify-center rounded-sm border-2 border-dashed border-stamp text-center font-mono text-[0.68rem] leading-tight text-stamp sm:flex"
					aria-hidden="true"
				>
					NOT<br />SENT
				</div>
				<Card.Header class="sm:pr-24">
					<Card.Title class="text-lg">{d.subject || '(no subject)'}</Card.Title>
					<Card.Description class="font-mono text-xs">
						From <span class="font-medium">{names[d.mailboxId] ?? 'a mailbox'}</span> · written by {who(d)} ·
						{when(d.updatedAt)}
					</Card.Description>
				</Card.Header>
				<Card.Content class="grid gap-3">
					<dl class="grid grid-cols-[4rem_1fr] gap-x-3 gap-y-1 text-sm">
						<dt class="text-muted-foreground">To</dt>
						<dd class="break-all">{d.to.join(', ')}</dd>
						{#if d.cc.length}<dt class="text-muted-foreground">Cc</dt>
							<dd class="break-all">{d.cc.join(', ')}</dd>{/if}
						{#if d.bcc.length}<dt class="text-muted-foreground">Bcc</dt>
							<dd class="break-all">{d.bcc.join(', ')}</dd>{/if}
					</dl>
					{#if d.html}
						<div class="flex gap-2 text-sm">
							<Button size="sm" variant={showHtml[d.id] ? 'ghost' : 'secondary'} onclick={() => (showHtml[d.id] = false)}>Text</Button>
							<Button size="sm" variant={showHtml[d.id] ? 'secondary' : 'ghost'} onclick={() => (showHtml[d.id] = true)}>HTML</Button>
						</div>
					{/if}
					{#if d.html && showHtml[d.id]}
						<iframe
							title="HTML version of {d.subject}"
							sandbox=""
							srcdoc={preview(d.html)}
							class="h-96 w-full rounded-md border bg-white"
						></iframe>
					{:else}
						<pre class="max-h-96 overflow-auto rounded-md bg-muted p-3 font-sans text-sm whitespace-pre-wrap">{d.text}</pre>
					{/if}
					{#if d.attachments.length}
						<div class="flex flex-wrap gap-2">
							{#each d.attachments as a (a.id)}
								{#if a.link}
									<Button variant="outline" size="sm" href={a.link.url} target="_blank" rel="noreferrer">
										{a.name} <span class="text-muted-foreground">{size(a.size)}, as a link</span>
									</Button>
								{:else}
									<Button variant="outline" size="sm" onclick={() => openFile(d, a.id)}>
										{a.name} <span class="text-muted-foreground">{size(a.size)}</span>
									</Button>
								{/if}
							{/each}
						</div>
						{#if d.attachments.some((a) => a.link)}
							<p class="text-sm text-muted-foreground">
								The mail gets a download link for files that are too large for it. Whoever has the mail can download them.
							</p>
						{/if}
					{/if}
				</Card.Content>
				<Card.Footer class="flex justify-end gap-2">
					<Button variant="outline" disabled={busy === d.id} onclick={() => (rejecting = d)}>Reject</Button>
					<Button disabled={busy === d.id} onclick={() => act(d, 'approve')}>
						{busy === d.id ? 'Sending…' : 'Approve and send'}
					</Button>
				</Card.Footer>
			</Card.Root>
		{/each}
	</div>
{/if}

{#if others.length}
	<div class="overflow-hidden rounded-lg border bg-card">
		<Table.Root>
			<Table.Header>
				<Table.Row>
					<Table.Head>Subject</Table.Head>
					<Table.Head class="hidden sm:table-cell">To</Table.Head>
					<Table.Head class="w-28">State</Table.Head>
					<Table.Head class="hidden w-44 md:table-cell">Changed</Table.Head>
					<Table.Head class="w-28"></Table.Head>
				</Table.Row>
			</Table.Header>
			<Table.Body>
				{#each others as d (d.id)}
					{@const linked = d.attachments.filter((a) => a.link)}
					<Table.Row class={linked.length ? 'border-b-0' : ''}>
						<Table.Cell class="max-w-0">
							<span class="block truncate font-medium">{d.subject || '(no subject)'}</span>
							<span class="block truncate text-sm text-muted-foreground">
								{names[d.mailboxId] ?? ''} · {who(d)}
								{#if d.lastError}· {d.lastError}{/if}
								{#if d.decisionNote}· “{d.decisionNote}”{/if}
								{#if d.attachments.length}· {d.attachments.length} attachment{d.attachments.length === 1 ? '' : 's'}{/if}
							</span>
						</Table.Cell>
						<Table.Cell class="hidden max-w-0 truncate sm:table-cell">{d.to.join(', ')}</Table.Cell>
						<Table.Cell>
							<Badge variant="outline" class={cn('font-mono uppercase tracking-wide', look[d.state]?.class)}>{d.stalled ? 'Stalled' : look[d.state]?.label}</Badge>
						</Table.Cell>
						<Table.Cell class="hidden text-muted-foreground md:table-cell">{when(d.updatedAt)}</Table.Cell>
						<Table.Cell class="text-right">
							{#if d.state === DraftState.FAILED || d.stalled}
								<Button size="sm" variant="outline" disabled={busy === d.id} onclick={() => act(d, 'retry')}>Retry</Button>
							{:else if d.state !== DraftState.SENDING}
								<Button size="sm" variant="ghost" disabled={busy === d.id} onclick={() => act(d, 'delete')}>Delete</Button>
							{/if}
						</Table.Cell>
					</Table.Row>
					{#if linked.length}
						<Table.Row>
							<Table.Cell colspan={5} class="pt-0 text-sm whitespace-normal text-muted-foreground">
								{#each linked as a (a.id)}
									<div class="flex flex-wrap items-center gap-x-3">
										<span class="min-w-0 py-1 wrap-anywhere">
											{#if a.link?.available}<a class="underline underline-offset-4" href={a.link.url} target="_blank" rel="noreferrer">{a.name}</a
												>{:else}{a.name}{/if} ({size(a.size)}): {linkState(a)}
										</span>
										{#if a.link?.available}
											<Button size="sm" variant="outline" class="h-7 px-2" onclick={() => (ending = { draft: d, file: a })}>Stop sharing</Button>
										{/if}
									</div>
								{/each}
							</Table.Cell>
						</Table.Row>
					{/if}
				{/each}
			</Table.Body>
		</Table.Root>
	</div>
	{#if next}
		<div class="mt-4 text-center"><Button variant="outline" onclick={() => load(next)}>Show more</Button></div>
	{/if}
{:else if loaded && !waiting.length}
	<Empty.Root class="border">
		<Empty.Header>
			<Empty.Title>Nothing here yet</Empty.Title>
			<Empty.Description>Drafts agents write show up here; the ones they want to send wait for you at the top.</Empty.Description>
		</Empty.Header>
	</Empty.Root>
{/if}

<Dialog.Root open={rejecting !== null} onOpenChange={(o) => !o && (rejecting = null)}>
	<Dialog.Content>
		<form class="grid gap-4" onsubmit={reject}>
			<Dialog.Header>
				<Dialog.Title>Reject “{rejecting?.subject || '(no subject)'}”</Dialog.Title>
				<Dialog.Description>Nothing is sent. The agent reads your note and can change the draft.</Dialog.Description>
			</Dialog.Header>
			<Textarea rows={3} maxlength={500} bind:value={note} placeholder="Why, or what to change (optional)" />
			<Dialog.Footer><Button type="submit" disabled={busy !== ''}>Reject</Button></Dialog.Footer>
		</form>
	</Dialog.Content>
</Dialog.Root>

<Dialog.Root open={ending !== null} onOpenChange={(o) => !o && (ending = null)}>
	<Dialog.Content>
		<form class="grid gap-4" onsubmit={stopSharing}>
			<Dialog.Header>
				<Dialog.Title class="break-all">Stop sharing “{ending?.file.name}”?</Dialog.Title>
				<Dialog.Description>
					The link in the mail stops working at once and mailgate deletes the file. This cannot be undone.
				</Dialog.Description>
			</Dialog.Header>
			<Dialog.Footer><Button type="submit" variant="destructive" disabled={busy !== ''}>Stop sharing</Button></Dialog.Footer>
		</form>
	</Dialog.Content>
</Dialog.Root>
