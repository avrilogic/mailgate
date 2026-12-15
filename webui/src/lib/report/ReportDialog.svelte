<script lang="ts">
	import { page } from '$app/state';
	import { toast } from 'svelte-sonner';
	import { Button } from '#lib/components/ui/button/index.js';
	import * as Dialog from '#lib/components/ui/dialog/index.js';
	import { Input } from '#lib/components/ui/input/index.js';
	import { Label } from '#lib/components/ui/label/index.js';
	import * as NativeSelect from '#lib/components/ui/native-select/index.js';
	import { Textarea } from '#lib/components/ui/textarea/index.js';
	import { errorText, reports } from '#lib/api.js';
	import { ReportKind, ReportTarget } from '#lib/gen/mailgate/v1/report_pb.js';

	let {
		open = $bindable(false),
		targets = [],
		authorInfo = []
	}: { open?: boolean; targets?: ReportTarget[]; authorInfo?: string[] } = $props();

	let target = $state(String(ReportTarget.OPERATOR));
	$effect(() => {
		if (targets.length && !targets.includes(Number(target))) target = String(targets[0]);
	});
	const toAuthor = $derived(Number(target) === ReportTarget.AUTHOR);

	let kind = $state(String(ReportKind.BUG));
	let title = $state('');
	let text = $state('');
	let contact = $state('');
	let busy = $state(false);

	async function submit(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		try {
			const r = await reports.submitReport({
				kind: Number(kind) as ReportKind,
				title,
				text,
				contact: toAuthor ? '' : contact,
				page: page.url.pathname,
				target: Number(target) as ReportTarget
			});
			toast.success(`Thanks! Sent as #${r.number}.`);
			open = false;
			title = text = '';
		} catch (err) {
			toast.error(errorText(err));
		} finally {
			busy = false;
		}
	}
</script>

<Dialog.Root bind:open>
	<Dialog.Content>
		<form class="grid gap-4" onsubmit={submit}>
			<Dialog.Header>
				<Dialog.Title>Report a problem or an idea</Dialog.Title>
				<Dialog.Description>
					Goes to the people who run mailgate. Leave out passwords and mail contents.
				</Dialog.Description>
			</Dialog.Header>
			{#if targets.length > 1}
				<div class="grid gap-2">
					<Label for="report-target">To whom?</Label>
					<NativeSelect.Root id="report-target" bind:value={target}>
						<NativeSelect.Option value={String(ReportTarget.OPERATOR)}>The people who run this installation</NativeSelect.Option>
						<NativeSelect.Option value={String(ReportTarget.AUTHOR)}>The author of mailgate</NativeSelect.Option>
					</NativeSelect.Root>
				</div>
			{/if}
			{#if toAuthor}
				<p class="text-sm text-muted-foreground">
					Goes to the author of mailgate with
					{authorInfo.length ? `this installation's ${authorInfo.join(', ')}` : 'nothing about this installation'}
					— never your name or address unless you write it into the text.
				</p>
			{/if}
			<div class="grid gap-2">
				<Label for="report-kind">What is it?</Label>
				<NativeSelect.Root id="report-kind" bind:value={kind}>
					<NativeSelect.Option value={String(ReportKind.BUG)}>Something is broken</NativeSelect.Option>
					<NativeSelect.Option value={String(ReportKind.IDEA)}>An idea</NativeSelect.Option>
					<NativeSelect.Option value={String(ReportKind.QUESTION)}>A question</NativeSelect.Option>
				</NativeSelect.Root>
			</div>
			<div class="grid gap-2">
				<Label for="report-title">In one line</Label>
				<Input id="report-title" required maxlength={200} bind:value={title} />
			</div>
			<div class="grid gap-2">
				<Label for="report-text">Details</Label>
				<Textarea id="report-text" rows={5} required maxlength={20000} bind:value={text} />
			</div>
			{#if !toAuthor}
				<div class="grid gap-2">
					<Label for="report-contact">Name for a reply <span class="text-muted-foreground">(optional)</span></Label>
					<Input id="report-contact" maxlength={200} bind:value={contact} />
				</div>
			{/if}
			<Dialog.Footer><Button type="submit" disabled={busy}>Send</Button></Dialog.Footer>
		</form>
	</Dialog.Content>
</Dialog.Root>
