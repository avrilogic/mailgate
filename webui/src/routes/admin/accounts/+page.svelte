<script lang="ts">
	import { onMount } from 'svelte';
	import Plus from '@lucide/svelte/icons/plus';
	import { toast } from 'svelte-sonner';
	import * as Alert from '#lib/components/ui/alert/index.js';
	import * as AlertDialog from '#lib/components/ui/alert-dialog/index.js';
	import { Badge } from '#lib/components/ui/badge/index.js';
	import { Button } from '#lib/components/ui/button/index.js';
	import * as Dialog from '#lib/components/ui/dialog/index.js';
	import { Input } from '#lib/components/ui/input/index.js';
	import { Label } from '#lib/components/ui/label/index.js';
	import { Switch } from '#lib/components/ui/switch/index.js';
	import * as Table from '#lib/components/ui/table/index.js';
	import { accounts, errorText } from '#lib/api.js';
	import { when } from '#lib/format.js';
	import type { Account } from '#lib/gen/mailgate/v1/account_pb.js';

	let rows = $state<Account[]>([]);
	let error = $state('');

	async function load() {
		try {
			rows = (await accounts.listAccounts({})).accounts;
			error = '';
		} catch (err) {
			error = errorText(err);
		}
	}
	onMount(load);

	let adding = $state(false);
	let email = $state('');
	let name = $state('');
	let isAdmin = $state(false);
	let busy = $state(false);
	/** The first password of a new account; the server shows it only once. */
	let created = $state<{ email: string; password: string }>();

	function start() {
		email = name = '';
		isAdmin = false;
		created = undefined;
		adding = true;
	}

	async function create(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		try {
			const res = await accounts.createAccount({ email, name, isAdmin });
			created = { email: res.account!.email, password: res.password };
			await load();
		} catch (err) {
			toast.error(errorText(err));
		} finally {
			busy = false;
		}
	}

	/** The account the admin is asked about before it is disabled. */
	let disabling = $state<Account>();
	let confirming = $state(false);

	async function disable() {
		confirming = false;
		try {
			await accounts.disableAccount({ id: disabling!.id });
			toast.success(`${disabling!.name} is disabled.`);
		} catch (err) {
			toast.error(errorText(err));
		}
		await load();
	}

	async function enable(a: Account) {
		try {
			await accounts.enableAccount({ id: a.id });
			toast.success(`${a.name} can sign in again.`);
		} catch (err) {
			toast.error(errorText(err));
		}
		await load();
	}
</script>

<svelte:head><title>Accounts · mailgate</title></svelte:head>

<div class="mb-4 flex items-center">
	<h2 class="mr-auto text-lg font-semibold tracking-tight">Accounts</h2>
	<Button onclick={start}><Plus /> New account</Button>
</div>

{#if error}
	<Alert.Root variant="destructive" class="mb-4"><Alert.Description>{error}</Alert.Description></Alert.Root>
{/if}

<div class="overflow-hidden rounded-lg border bg-card">
	<Table.Root>
		<Table.Header>
			<Table.Row>
				<Table.Head>Name</Table.Head>
				<Table.Head>E-mail</Table.Head>
				<Table.Head class="hidden w-48 sm:table-cell">Since</Table.Head>
				<Table.Head class="w-24"><span class="sr-only">Action</span></Table.Head>
			</Table.Row>
		</Table.Header>
		<Table.Body>
			{#each rows as a (a.id)}
				<Table.Row class={a.disabledAt ? 'text-muted-foreground' : ''}>
					<Table.Cell class="font-medium">
						{a.name}
						{#if a.isAdmin}<Badge variant="secondary" class="ml-2">Admin</Badge>{/if}
						{#if a.disabledAt}<Badge variant="outline" class="ml-2">Disabled {when(a.disabledAt)}</Badge>{/if}
					</Table.Cell>
					<Table.Cell>{a.email}</Table.Cell>
					<Table.Cell class="hidden text-muted-foreground sm:table-cell">{when(a.createdAt)}</Table.Cell>
					<Table.Cell class="text-right">
						{#if a.disabledAt}
							<Button size="sm" variant="ghost" onclick={() => enable(a)}>Enable</Button>
						{:else}
							<Button size="sm" variant="ghost" onclick={() => ((disabling = a), (confirming = true))}>Disable</Button>
						{/if}
					</Table.Cell>
				</Table.Row>
			{/each}
		</Table.Body>
	</Table.Root>
</div>

<AlertDialog.Root bind:open={confirming}>
	<AlertDialog.Content>
		<AlertDialog.Header>
			<AlertDialog.Title>Disable this account?</AlertDialog.Title>
			<AlertDialog.Description>
				{disabling?.email} is signed out everywhere and their agents lose access at once. Nothing is deleted. You can enable
				the account again; the agents then have to connect again.
			</AlertDialog.Description>
		</AlertDialog.Header>
		<AlertDialog.Footer>
			<AlertDialog.Cancel>Keep</AlertDialog.Cancel>
			<AlertDialog.Action onclick={disable}>Disable</AlertDialog.Action>
		</AlertDialog.Footer>
	</AlertDialog.Content>
</AlertDialog.Root>

<Dialog.Root bind:open={adding}>
	<Dialog.Content>
		{#if created}
			<Dialog.Header>
				<Dialog.Title>Account created</Dialog.Title>
				<Dialog.Description>
					Hand this password to {created.email}. It is shown only now; they should change it.
				</Dialog.Description>
			</Dialog.Header>
			<code class="rounded-md bg-muted p-3 font-mono text-sm break-all select-all">{created.password}</code>
			<Dialog.Footer><Button onclick={() => (adding = false)}>Done</Button></Dialog.Footer>
		{:else}
			<form class="grid gap-4" onsubmit={create}>
				<Dialog.Header>
					<Dialog.Title>New account</Dialog.Title>
					<Dialog.Description>The server makes up a first password.</Dialog.Description>
				</Dialog.Header>
				<div class="grid gap-2">
					<Label for="name">Name</Label>
					<Input id="name" required maxlength={80} bind:value={name} />
				</div>
				<div class="grid gap-2">
					<Label for="email">E-mail</Label>
					<Input id="email" type="email" required bind:value={email} />
				</div>
				<div class="flex items-center gap-2">
					<Switch id="admin" bind:checked={isAdmin} />
					<Label for="admin">May manage accounts</Label>
				</div>
				<Dialog.Footer><Button type="submit" disabled={busy}>Create</Button></Dialog.Footer>
			</form>
		{/if}
	</Dialog.Content>
</Dialog.Root>

