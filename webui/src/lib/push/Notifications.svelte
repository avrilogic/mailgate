<script lang="ts">
	import { onMount } from 'svelte';
	import { toast } from 'svelte-sonner';
	import { Button } from '#lib/components/ui/button/index.js';
	import * as Card from '#lib/components/ui/card/index.js';
	import { errorText, push } from '#lib/api.js';
	import { current, disable, enable, supported } from './push.js';

	let available = $state(false);
	let on = $state(false);
	let busy = $state(false);
	let reason = $state('');

	onMount(async () => {
		if (!supported()) {
			reason = 'This browser cannot get notifications. On an iPhone, add mailgate to the home screen first (Share → Add to Home Screen) and open it from there.';
			return;
		}
		try {
			available = !!(await push.getPushKey({})).key;
			if (!available) reason = 'Push is not set up on this server.';
			on = !!(await current());
		} catch (err) {
			reason = errorText(err);
		}
	});

	async function toggle() {
		busy = true;
		try {
			if (on) {
				await disable();
				on = false;
			} else {
				await enable();
				on = true;
				toast.success('This device gets a notification when a draft waits.');
			}
		} catch (err) {
			toast.error(err instanceof Error && !('code' in err) ? err.message : errorText(err));
		} finally {
			busy = false;
		}
	}

	async function test() {
		try {
			const r = await push.sendTestPush({});
			toast.success(`Sent to ${r.devices} device${r.devices === 1 ? '' : 's'}.`);
		} catch (err) {
			toast.error(errorText(err));
		}
	}
</script>

<Card.Root>
	<Card.Header>
		<Card.Title>Notifications on this device</Card.Title>
		<Card.Description>
			Get told when an agent wants to send something, and approve it from the notification.
		</Card.Description>
	</Card.Header>
	<Card.Content class="flex flex-wrap gap-2">
		{#if available}
			<Button variant={on ? 'outline' : 'default'} disabled={busy} onclick={toggle}>{on ? 'Turn off' : 'Turn on'}</Button>
			{#if on}<Button variant="ghost" onclick={test}>Send a test</Button>{/if}
		{:else}
			<p class="text-sm text-muted-foreground">{reason}</p>
		{/if}
	</Card.Content>
</Card.Root>
