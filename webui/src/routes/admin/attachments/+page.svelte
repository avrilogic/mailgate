<script lang="ts">
	import { onMount } from 'svelte';
	import { toast } from 'svelte-sonner';
	import * as Alert from '#lib/components/ui/alert/index.js';
	import { Button } from '#lib/components/ui/button/index.js';
	import * as Card from '#lib/components/ui/card/index.js';
	import * as Field from '#lib/components/ui/field/index.js';
	import { Input } from '#lib/components/ui/input/index.js';
	import { Switch } from '#lib/components/ui/switch/index.js';
	import { admin, errorText } from '#lib/api.js';
	import { size } from '#lib/format.js';
	import type { Settings } from '#lib/gen/mailgate/v1/admin_pb.js';

	/** Numbers that may be left empty; then the default counts. */
	type Key = 'maxAttachmentMb' | 'maxLinkGb' | 'keepDays' | 'keepAfterDays' | 'spaceGb';
	type Values = Partial<Record<Key, number | null>>;

	let loaded = $state(false);
	let error = $state('');
	let busy = $state(false);
	let version = 0n;
	let defaults = $state<Partial<Settings>>({});
	let canShare = $state(false);
	let usedSpace = $state(0n);
	let values = $state<Values>({});
	let shareLinks = $state(false);
	const threshold = $derived(values.maxAttachmentMb ?? defaults.maxAttachmentMb);

	function show(s: Settings | undefined) {
		values = {
			maxAttachmentMb: s?.maxAttachmentMb,
			maxLinkGb: s?.maxLinkGb,
			keepDays: s?.keepDays,
			keepAfterDays: s?.keepAfterDays,
			spaceGb: s?.spaceGb
		};
		shareLinks = s?.shareLinks ?? false;
	}

	async function load() {
		try {
			const p = await admin.getPlatform({});
			version = p.settingsVersion;
			defaults = p.defaultSettings ?? {};
			canShare = p.canShareLinks;
			usedSpace = p.usedSpace;
			show(p.settings);
			loaded = true;
			error = '';
		} catch (err) {
			error = errorText(err);
		}
	}
	onMount(load);

	async function save(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		try {
			const r = await admin.updateSettings({
				version,
				settings: {
					shareLinks,
					maxAttachmentMb: values.maxAttachmentMb ?? undefined,
					maxLinkGb: values.maxLinkGb ?? undefined,
					keepDays: values.keepDays ?? undefined,
					keepAfterDays: values.keepAfterDays ?? undefined,
					spaceGb: values.spaceGb ?? undefined
				}
			});
			version = r.version;
			show(r.settings);
			toast.success('Saved.');
		} catch (err) {
			toast.error(errorText(err));
		} finally {
			busy = false;
		}
	}
</script>

<svelte:head><title>Attachments · mailgate</title></svelte:head>

{#snippet number(key: Key, label: string, description: string)}
	<Field.Field>
		<Field.Label for={key}>{label}</Field.Label>
		<Input id={key} type="number" min={1} step={1} placeholder={String(defaults[key] ?? '')} class="max-w-32" bind:value={values[key]} />
		<Field.Description>{description}</Field.Description>
	</Field.Field>
{/snippet}

{#if error}
	<Alert.Root variant="destructive" class="mb-4"><Alert.Description>{error}</Alert.Description></Alert.Root>
{/if}

{#if loaded}
	<form onsubmit={save} class="grid gap-6">
		<Card.Root>
			<Card.Header>
				<Card.Title>Attachments</Card.Title>
				<Card.Description>
					What agents and people may put on a draft. A change counts at once. A field left empty has the default, shown in grey.
				</Card.Description>
			</Card.Header>
			<Card.Content>
				{@render number(
					'maxAttachmentMb',
					'Largest attachment, in MB',
					'A file grows by a third inside an e-mail, and many mail servers take only 20 to 25 MB per e-mail.'
				)}
			</Card.Content>
		</Card.Root>

		<Card.Root>
			<Card.Header>
				<Card.Title>Larger files</Card.Title>
				<Card.Description>mailgate keeps the file, and the e-mail gets a download link.</Card.Description>
			</Card.Header>
			<Card.Content class="grid gap-6">
				{#if !canShare}
					<Alert.Root>
						<Alert.Description>
							The server has no folder for files yet. Set MAILGATE_FILES_DIR to a folder that survives an update, then you can switch
							this on.
						</Alert.Description>
					</Alert.Root>
				{/if}
				<Field.Field orientation="horizontal">
					<Switch id="share-links" bind:checked={shareLinks} disabled={!canShare} />
					<Field.Content>
						<Field.Label for="share-links">Send files over {threshold} MB as a link</Field.Label>
						<Field.Description>Whoever has the e-mail can download the file, without signing in.</Field.Description>
					</Field.Content>
				</Field.Field>
				{#if shareLinks}
					<div class="grid gap-6 sm:grid-cols-2">
						{@render number('maxLinkGb', 'Largest file, in GB', 'Files over this size are refused.')}
						{@render number('spaceGb', 'Space for all files, in GB', `${size(usedSpace)} in use now. When it is full, new files are refused.`)}
						{@render number('keepDays', 'Keep a file for, in days', 'Counted from the day the e-mail is sent.')}
						{@render number(
							'keepAfterDays',
							'After the first download, in days',
							'The file goes this long after somebody downloaded it completely, if that is earlier.'
						)}
					</div>
					<p class="text-sm text-muted-foreground">
						The e-mail names the date. Files that are on a draft already keep the time they were given.
					</p>
				{/if}
			</Card.Content>
		</Card.Root>
		<div><Button type="submit" disabled={busy}>Save</Button></div>
	</form>
{/if}
