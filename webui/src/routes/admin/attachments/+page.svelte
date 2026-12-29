<script lang="ts">
	import { onMount } from 'svelte';
	import { toast } from 'svelte-sonner';
	import * as Alert from '#lib/components/ui/alert/index.js';
	import { Button } from '#lib/components/ui/button/index.js';
	import * as Card from '#lib/components/ui/card/index.js';
	import * as Field from '#lib/components/ui/field/index.js';
	import { Input } from '#lib/components/ui/input/index.js';
	import { admin, errorText } from '#lib/api.js';

	let loaded = $state(false);
	let error = $state('');
	let busy = $state(false);
	let version = 0n;
	let defaultMb = $state(0);
	/** Empty: the server's default counts. */
	let maxMb = $state<number | null>();

	async function load() {
		try {
			const p = await admin.getPlatform({});
			version = p.settingsVersion;
			defaultMb = p.defaultSettings?.maxAttachmentMb ?? 0;
			maxMb = p.settings?.maxAttachmentMb;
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
			const r = await admin.updateSettings({ version, settings: { maxAttachmentMb: maxMb ?? undefined } });
			version = r.version;
			maxMb = r.settings?.maxAttachmentMb;
			toast.success('Saved.');
		} catch (err) {
			toast.error(errorText(err));
		} finally {
			busy = false;
		}
	}
</script>

<svelte:head><title>Attachments · mailgate</title></svelte:head>

{#if error}
	<Alert.Root variant="destructive" class="mb-4"><Alert.Description>{error}</Alert.Description></Alert.Root>
{/if}

{#if loaded}
	<Card.Root>
		<Card.Header>
			<Card.Title>Attachments</Card.Title>
			<Card.Description>What agents and people may put on a draft. A change counts at once.</Card.Description>
		</Card.Header>
		<Card.Content>
			<form onsubmit={save} class="grid gap-6">
				<Field.Field>
					<Field.Label for="max-mb">Largest file, in MB</Field.Label>
					<Input id="max-mb" type="number" min={1} step={1} placeholder={String(defaultMb)} class="max-w-32" bind:value={maxMb} />
					<Field.Description>
						Leave it empty for the server's default, {defaultMb} MB. A file grows by a third inside an e-mail, and many mail
						servers take only 20 to 25 MB per e-mail.
					</Field.Description>
				</Field.Field>
				<div><Button type="submit" disabled={busy}>Save</Button></div>
			</form>
		</Card.Content>
	</Card.Root>
{/if}
