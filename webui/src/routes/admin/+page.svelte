<script lang="ts">
	import * as Alert from '#lib/components/ui/alert/index.js';
	import { Badge } from '#lib/components/ui/badge/index.js';
	import * as Card from '#lib/components/ui/card/index.js';
	import { admin, errorText } from '#lib/api.js';
	import type { GetPlatformResponse } from '#lib/gen/mailgate/v1/admin_pb.js';

	let p = $state<GetPlatformResponse | null>(null);
	let error = $state('');
	$effect(() => {
		admin.getPlatform({}).then(
			(r) => (p = r),
			(err) => (error = errorText(err))
		);
	});
</script>

<svelte:head><title>Platform · mailgate</title></svelte:head>

{#if error}
	<Alert.Root variant="destructive"><Alert.Description>{error}</Alert.Description></Alert.Root>
{:else if p}
	<div class="grid gap-4">
		<p class="text-sm text-muted-foreground">
			These settings come from the server's configuration and change there (MAILGATE_* variables; see
			docu/configuration.md in the repository).
		</p>
		{#snippet row(label: string, on: boolean, detail = '')}
			<div class="flex items-center gap-3 border-b py-3 text-sm last:border-0">
				<span class="grow">{label}</span>
				{#if detail}<span class="text-muted-foreground">{detail}</span>{/if}
				<Badge variant={on ? 'default' : 'outline'}>{on ? 'On' : 'Off'}</Badge>
			</div>
		{/snippet}
		<Card.Root>
			<Card.Header>
				<Card.Title>Installation</Card.Title>
				<Card.Description>{p.publicUrl} · version {p.version} · {p.accounts} accounts</Card.Description>
			</Card.Header>
		</Card.Root>
		<Card.Root>
			<Card.Header><Card.Title>Signing up and in</Card.Title></Card.Header>
			<Card.Content>
				{@render row('Anybody may sign up (otherwise by invitation)', p.openSignUp)}
				{@render row('Sign in with Google', p.googleSignIn)}
			</Card.Content>
		</Card.Root>
		<Card.Root>
			<Card.Header><Card.Title>Notifications and reports</Card.Title></Card.Header>
			<Card.Content>
				{@render row('Push notifications', p.push)}
				{@render row('“Report a problem” to your postgate', p.postgateUrl !== '', p.postgateUrl)}
				{@render row(
					'Reports to the author of mailgate',
					p.upstreamReports,
					p.upstreamReports ? `${p.upstreamReporters} may · sends ${p.upstreamInfo.join(', ') || 'nothing'}` : ''
				)}
			</Card.Content>
		</Card.Root>
		<Card.Root>
			<Card.Header><Card.Title>Mail servers</Card.Title></Card.Header>
			<Card.Content>
				{@render row('Allowed ports', true, p.mailPorts.join(', '))}
				{@render row('Servers in private networks', p.mailPrivateNetworks)}
			</Card.Content>
		</Card.Root>
		<Card.Root>
			<Card.Header><Card.Title>Pages</Card.Title></Card.Header>
			<Card.Content class="text-sm">
				{p.pages.length ? p.pages.join(' · ') : 'No pages: imprint and privacy policy are missing (MAILGATE_PAGES_DIR).'}
			</Card.Content>
		</Card.Root>
	</div>
{/if}
