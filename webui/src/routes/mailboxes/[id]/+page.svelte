<script lang="ts">
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import { toast } from 'svelte-sonner';
	import * as Alert from '#lib/components/ui/alert/index.js';
	import * as AlertDialog from '#lib/components/ui/alert-dialog/index.js';
	import { Button } from '#lib/components/ui/button/index.js';
	import * as Card from '#lib/components/ui/card/index.js';
	import { Input } from '#lib/components/ui/input/index.js';
	import { Label } from '#lib/components/ui/label/index.js';
	import * as NativeSelect from '#lib/components/ui/native-select/index.js';
	import { Textarea } from '#lib/components/ui/textarea/index.js';
	import { errorText, isStale, mailboxes } from '#lib/api.js';
	import { when } from '#lib/format.js';
	import { Security, SendLevel, SentCopy, type Mailbox } from '#lib/gen/mailgate/v1/mailbox_pb.js';
	import { emptyForm, fromSettings, level, levels, toSettings, usualPort, type Form } from '#lib/mailbox/mailbox.js';

	const id = $derived(page.params.id ?? 'new');
	const creating = $derived(id === 'new');

	let mailbox = $state<Mailbox | null>(null);
	let form = $state<Form>(emptyForm());
	let error = $state('');
	let busy = $state(false);
	let found = $state('');
	let advanced = $state(false);

	async function load(id: string) {
		error = '';
		if (id === 'new') {
			mailbox = null;
			form = emptyForm();
			return;
		}
		try {
			mailbox = (await mailboxes.getMailbox({ id })).mailbox ?? null;
			form = fromSettings(mailbox?.settings);
		} catch (err) {
			error = errorText(err);
		}
	}
	$effect(() => {
		load(id);
	});

	// The address suggests the servers, like Thunderbird.
	let suggested = '';
	async function suggest() {
		const address = form.address.trim();
		if (!creating || !address.includes('@') || address === suggested) return;
		suggested = address;
		try {
			const s = await mailboxes.suggestSettings({ address });
			if (!s.found) {
				found = 'No settings found for this address; enter them by hand.';
				advanced = true;
				return;
			}
			form.imapHost = s.imap?.host ?? '';
			form.imapPort = s.imap?.port ?? 993;
			form.imapSecurity = s.imap?.security ?? Security.TLS;
			form.smtpHost = s.smtp?.host ?? '';
			form.smtpPort = s.smtp?.port ?? 587;
			form.smtpSecurity = s.smtp?.security ?? Security.STARTTLS;
			if (s.username && s.username !== address) form.username = s.username;
			if (!form.name) form.name = s.provider || address;
			found = `Settings found${s.provider ? ` for ${s.provider}` : ''}. Check them under Servers if the login fails.`;
		} catch {
			found = '';
		}
	}

	async function test() {
		busy = true;
		try {
			const r = await mailboxes.testMailbox({ settings: toSettings(form), password: form.password });
			toast.success(`Login works. Drafts: ${r.draftsFolder || 'not found'}, Sent: ${r.sentFolder || 'not found'}.`);
		} catch (err) {
			toast.error(errorText(err));
		} finally {
			busy = false;
		}
	}

	async function save(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		error = '';
		try {
			if (creating) {
				const r = await mailboxes.createMailbox({ settings: toSettings(form), password: form.password });
				toast.success('Mailbox added.');
				await goto(`/mailboxes/${r.mailbox!.id}`);
			} else {
				const r = await mailboxes.updateMailbox({
					id,
					version: mailbox!.version,
					settings: toSettings(form),
					password: form.password
				});
				mailbox = r.mailbox ?? null;
				form = fromSettings(mailbox?.settings);
				toast.success('Saved.');
			}
		} catch (err) {
			error = errorText(err);
			if (isStale(err)) await load(id);
		} finally {
			busy = false;
		}
	}

	let confirming = $state(false);
	async function remove() {
		try {
			await mailboxes.deleteMailbox({ id, version: mailbox!.version });
			toast.success('Mailbox removed.');
			await goto('/');
		} catch (err) {
			toast.error(errorText(err));
		}
	}

	function security(kind: 'imap' | 'smtp', value: string) {
		const s = Number(value) as Security;
		if (kind === 'imap') {
			form.imapSecurity = s;
			form.imapPort = usualPort('imap', s);
		} else {
			form.smtpSecurity = s;
			form.smtpPort = usualPort('smtp', s);
		}
	}
</script>

<svelte:head><title>{creating ? 'Add mailbox' : (mailbox?.settings?.name ?? 'Mailbox')} · mailgate</title></svelte:head>

<div class="mb-4 flex items-center gap-3">
	<h1 class="mr-auto text-xl font-semibold tracking-tight">{creating ? 'Add mailbox' : mailbox?.settings?.name}</h1>
	{#if !creating && mailbox}
		<Button variant="outline" onclick={() => (confirming = true)}>Remove</Button>
	{/if}
</div>

{#if mailbox?.checkError}
	<Alert.Root variant="destructive" class="mb-4">
		<Alert.Description>The last login failed: {mailbox.checkError}</Alert.Description>
	</Alert.Root>
{/if}

<form class="grid gap-4" onsubmit={save}>
	{#if error}
		<Alert.Root variant="destructive"><Alert.Description>{error}</Alert.Description></Alert.Root>
	{/if}

	<Card.Root>
		<Card.Header>
			<Card.Title>Account</Card.Title>
			<Card.Description>
				Use an app password, not your normal one. Gmail, Outlook and most providers make one in the account's
				security settings; mailcow under Settings → App passwords.
			</Card.Description>
		</Card.Header>
		<Card.Content class="grid gap-4 sm:grid-cols-2">
			<div class="grid gap-2">
				<Label for="address">E-mail address</Label>
				<Input id="address" type="email" required bind:value={form.address} onblur={suggest} />
			</div>
			<div class="grid gap-2">
				<Label for="name">Name</Label>
				<Input id="name" required maxlength={60} bind:value={form.name} placeholder="Work, Private, …" />
			</div>
			<div class="grid gap-2">
				<Label for="app-password">App password</Label>
				<Input
					id="app-password"
					type="password"
					required={creating}
					bind:value={form.password}
					placeholder={creating ? '' : 'unchanged'}
				/>
			</div>
			<div class="grid gap-2">
				<Label for="login">User name <span class="text-muted-foreground">(if not the address)</span></Label>
				<Input id="login" bind:value={form.username} />
			</div>
			{#if found}
				<p class="text-sm text-muted-foreground sm:col-span-2">{found}</p>
			{/if}
		</Card.Content>
	</Card.Root>

	<Card.Root>
		<Card.Header>
			<Card.Title>What agents may do</Card.Title>
		</Card.Header>
		<Card.Content class="grid gap-3">
			{#each levels as l (l.value)}
				<label class="flex items-start gap-3 rounded-md border p-3 has-checked:border-primary has-checked:bg-accent">
					<input type="radio" name="level" class="mt-1" value={l.value} bind:group={form.level} />
					<span>
						<span class="font-medium">{l.label}</span>
						<span class="block text-sm text-muted-foreground">{l.text}</span>
					</span>
				</label>
			{/each}
			{#if form.level === SendLevel.ALLOWLIST}
				<div class="grid gap-2">
					<Label for="allowlist">Allowlist</Label>
					<Textarea
						id="allowlist"
						rows={3}
						bind:value={form.allowlist}
						placeholder={'anna@example.com\n@my-company.com'}
					/>
					<p class="text-sm text-muted-foreground">One address or @domain per line.</p>
				</div>
			{/if}
			{#if form.level === SendLevel.ALLOWLIST || form.level === SendLevel.DIRECT}
				<div class="grid max-w-xs gap-2">
					<Label for="daily-limit">At most this many without approval per 24 hours</Label>
					<Input id="daily-limit" type="number" min={0} max={1000} bind:value={form.dailyLimit} />
					<p class="text-sm text-muted-foreground">0: no limit. Beyond it, drafts wait for you again.</p>
				</div>
			{/if}
		</Card.Content>
	</Card.Root>

	<Card.Root>
		<Card.Header>
			<Card.Title>Servers</Card.Title>
			{#if creating && !advanced}
				<Card.Action><Button variant="ghost" size="sm" onclick={() => (advanced = true)}>Show</Button></Card.Action>
			{/if}
		</Card.Header>
		{#if advanced || !creating}
			<Card.Content class="grid gap-4 sm:grid-cols-[1fr_7rem_9rem]">
				<div class="grid gap-2">
					<Label for="imap-host">IMAP server</Label>
					<Input id="imap-host" required bind:value={form.imapHost} />
				</div>
				<div class="grid gap-2">
					<Label for="imap-port">Port</Label>
					<Input id="imap-port" type="number" min={1} max={65535} required bind:value={form.imapPort} />
				</div>
				<div class="grid gap-2">
					<Label for="imap-security">Security</Label>
					<NativeSelect.Root
						id="imap-security"
						value={String(form.imapSecurity)}
						onchange={(e) => security('imap', e.currentTarget.value)}
					>
						<NativeSelect.Option value={String(Security.TLS)}>TLS</NativeSelect.Option>
						<NativeSelect.Option value={String(Security.STARTTLS)}>STARTTLS</NativeSelect.Option>
					</NativeSelect.Root>
				</div>
				<div class="grid gap-2">
					<Label for="smtp-host">SMTP server</Label>
					<Input id="smtp-host" required bind:value={form.smtpHost} />
				</div>
				<div class="grid gap-2">
					<Label for="smtp-port">Port</Label>
					<Input id="smtp-port" type="number" min={1} max={65535} required bind:value={form.smtpPort} />
				</div>
				<div class="grid gap-2">
					<Label for="smtp-security">Security</Label>
					<NativeSelect.Root
						id="smtp-security"
						value={String(form.smtpSecurity)}
						onchange={(e) => security('smtp', e.currentTarget.value)}
					>
						<NativeSelect.Option value={String(Security.TLS)}>TLS</NativeSelect.Option>
						<NativeSelect.Option value={String(Security.STARTTLS)}>STARTTLS</NativeSelect.Option>
					</NativeSelect.Root>
				</div>
				{#if !creating}
					<div class="grid gap-2">
						<Label for="drafts">Drafts folder</Label>
						<Input id="drafts" bind:value={form.draftsFolder} />
					</div>
					<div class="grid gap-2 sm:col-span-2">
						<Label for="sent">Sent folder</Label>
						<Input id="sent" bind:value={form.sentFolder} />
					</div>
					<div class="grid gap-2 sm:col-span-3">
						<Label for="sent-copy">Copy of sent mail</Label>
						<NativeSelect.Root
							id="sent-copy"
							value={String(form.sentCopy)}
							onchange={(e) => (form.sentCopy = Number(e.currentTarget.value) as SentCopy)}
						>
							<NativeSelect.Option value={String(SentCopy.APPEND)}>mailgate files it in the Sent folder</NativeSelect.Option>
							<NativeSelect.Option value={String(SentCopy.SERVER)}>The server does it (Gmail)</NativeSelect.Option>
						</NativeSelect.Root>
					</div>
				{/if}
			</Card.Content>
		{/if}
	</Card.Root>

	<div class="flex flex-wrap items-center gap-3">
		<Button type="submit" disabled={busy}>{creating ? 'Test and add' : 'Save'}</Button>
		<Button variant="outline" disabled={busy || !form.password} onclick={test}>Test login</Button>
		{#if mailbox}
			<span class="text-sm text-muted-foreground">
				{level(mailbox.settings!.sendLevel).label} · checked {when(mailbox.checkedAt)}
			</span>
		{/if}
	</div>
</form>

<AlertDialog.Root bind:open={confirming}>
	<AlertDialog.Content>
		<AlertDialog.Header>
			<AlertDialog.Title>Remove this mailbox?</AlertDialog.Title>
			<AlertDialog.Description>
				Agents lose access to it. The mail on the server stays where it is.
			</AlertDialog.Description>
		</AlertDialog.Header>
		<AlertDialog.Footer>
			<AlertDialog.Cancel>Keep</AlertDialog.Cancel>
			<AlertDialog.Action onclick={remove}>Remove</AlertDialog.Action>
		</AlertDialog.Footer>
	</AlertDialog.Content>
</AlertDialog.Root>
