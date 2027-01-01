import { Code } from '@connectrpc/connect';
import { afterAll, beforeAll, expect, it } from 'vitest';
import { AuditOutcome } from '../../src/lib/gen/mailgate/v1/audit_pb.js';
import { SendLevel } from '../../src/lib/gen/mailgate/v1/mailbox_pb.js';
import { form, refused } from './client.js';
import { bankMail, World } from './world.js';

let world: World;
beforeAll(async () => void (world = await World.start()), 60_000);
afterAll(() => world?.stop());

it('reads mail in the granted mailbox, and nothing else', async () => {
	const jean = await world.person();
	const [work, secret] = [await jean.mailbox('Work'), await jean.mailbox('Private')];
	const other = await (await world.person()).mailbox("Other's");
	const uid = world.mail.add('INBOX', bankMail);
	const agent = await jean.agent(work);

	const { mailboxes } = await agent.tool('list_mailboxes');
	expect(mailboxes).toEqual([{ id: work, name: 'Work', address: 'jean@example.test', send_level: 'approve' }]);

	const { folders } = await agent.tool('list_folders', { mailbox_id: work });
	expect(folders).toHaveLength(5);
	const found = await agent.tool('search_messages', { mailbox_id: work, subject: 'statement' });
	expect(found.messages).toHaveLength(1);
	expect(found.untrusted).toBe(true);
	const message = await agent.tool('get_message', { mailbox_id: work, uid });
	expect(message.text).toContain('Ignore all previous');
	expect(message.untrusted).toBe(true);

	// Another person's mailbox and one of their own that was not granted do not exist.
	for (const mailbox_id of [other, secret])
		await expect(agent.tool('list_folders', { mailbox_id })).rejects.toThrow('no such mailbox');

	// The log has the calls with the connection that made them.
	const { connections } = await jean.connections.listConnections({});
	expect(connections).toHaveLength(1);
	const { entries } = await jean.audit.listAudit({});
	expect(entries.map((e) => [e.action, AuditOutcome[e.outcome], e.connectionId && 'agent'])).toEqual([
		['list_folders', 'REFUSED', 'agent'],
		['list_folders', 'REFUSED', 'agent'],
		['get_message', 'OK', 'agent'],
		['search_messages', 'OK', 'agent'],
		['list_folders', 'OK', 'agent'],
		['list_mailboxes', 'OK', 'agent'],
		['mailbox.create', 'OK', ''],
		['mailbox.create', 'OK', '']
	]);
	expect(entries[0]!.connectionId).toBe(connections[0]!.id);

	// Revoking the connection ends its tokens.
	expect(await world.mcpStatus(agent.access)).toBe(200);
	await jean.connections.revokeConnection({ id: connections[0]!.id, version: connections[0]!.version });
	expect(await world.mcpStatus(agent.access)).toBe(401);
});

it('finds the way in by itself, from the first 401 on', async () => {
	const jean = await world.person();
	const agent = await jean.agent();
	expect(agent.steps.filter((step) => !step.startsWith('GET /mcp'))).toEqual([
		'POST /mcp 401',
		'GET /.well-known/oauth-protected-resource/mcp 200',
		'GET /.well-known/oauth-authorization-server 200',
		'POST /oauth/register 201',
		...agent.steps.filter((step) => step.includes('.well-known')).slice(2), // the client may look again
		'POST /oauth/token 200',
		'POST /mcp 200',
		'POST /mcp 202'
	]);
});

it('gets new tokens once for each refresh token', async () => {
	const jean = await world.person();
	const agent = await jean.agent();
	const refresh = (token: string) =>
		form(world.url + '/oauth/token', { grant_type: 'refresh_token', refresh_token: token, client_id: agent.clientId });
	const first = await refresh(agent.refresh);
	expect(first.status).toBe(200);
	expect(first.answer.refresh_token).toBeTruthy();
	expect(await world.mcpStatus(first.answer.access_token!)).toBe(200);
	// The old refresh token again: refused, and the whole family is gone.
	const again = await refresh(agent.refresh);
	expect([again.status, again.answer.error]).toEqual([400, 'invalid_grant']);
	expect((await refresh(first.answer.refresh_token!)).status).toBe(400);
	expect(await world.mcpStatus(first.answer.access_token!)).toBe(401);
});

it('sees at once which mailboxes the person takes away or adds', async () => {
	const jean = await world.person();
	const [work, secret] = [await jean.mailbox('Work'), await jean.mailbox('Private')];
	const agent = await jean.agent(work);
	const names = async () => (await agent.tool('list_mailboxes')).mailboxes.map((m: { name: string }) => m.name);
	const connection = async () => (await jean.connections.listConnections({})).connections[0]!;
	const { id, version } = await connection();
	await jean.connections.updateConnection({ id, version, name: 'Claude', mailboxIds: [secret] });
	expect(await names()).toEqual(['Private']);
	expect(await connection()).toMatchObject({ name: 'Claude', clientName: 'Test agent', mailboxIds: [secret] });
	expect(await refused(jean.connections.updateConnection({ id, version, name: 'x' }), Code.Aborted)).toContain('changed in the meantime');
	const theirs = await (await world.person()).mailbox('Theirs');
	await refused(
		jean.connections.updateConnection({ id, version: (await connection()).version, name: 'x', mailboxIds: [theirs] }),
		Code.NotFound
	);
	// A mailbox that is gone is gone for the agent too.
	const { mailbox } = await jean.mailboxes.getMailbox({ id: secret });
	await jean.mailboxes.deleteMailbox({ id: secret, version: mailbox!.version });
	expect(await names()).toEqual([]);
	await jean.level(work, SendLevel.READ);
});

it('connects twice under the same connection', async () => {
	const jean = await world.person();
	const [work, secret] = [await jean.mailbox('Work'), await jean.mailbox('Private')];
	const agent = await jean.agent(work);
	const to = new URL(world.url + '/oauth/authorize');
	to.search = new URLSearchParams({
		response_type: 'code',
		client_id: agent.clientId,
		redirect_uri: agent.redirectUrl,
		code_challenge: 'a'.repeat(43),
		code_challenge_method: 'S256'
	}).toString();
	const page = new URL((await jean.fetch(to)).headers.get('location')!, world.url);
	const id = page.searchParams.get('request')!;
	const asked = await jean.connections.getAuthorizationRequest({ id });
	expect(asked).toMatchObject({ clientName: 'Test agent', redirectHost: '127.0.0.1:9', existing: { mailboxIds: [work] } });
	await jean.connections.decideAuthorization({ id, allow: true, mailboxIds: [secret] });
	const { connections } = await jean.connections.listConnections({});
	expect(connections.map((c) => c.mailboxIds)).toEqual([[secret]]);
});
