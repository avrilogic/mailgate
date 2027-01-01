// specs/002-disable-accounts. Running calls are cut within seconds.
import { Code } from '@connectrpc/connect';
import { createHash } from 'node:crypto';
import { afterAll, beforeAll, expect, it } from 'vitest';
import { Browser, form, refused } from './client.js';
import { consent, Running, World, type Agent, type Person } from './world.js';

let world: World;
beforeAll(async () => void (world = await World.start()), 60_000);
afterAll(() => world?.stop());

let stuck = 0;
/** Starts a call of an agent that hangs in the mail server. */
async function slowCall(agent: Agent, mailbox: string): Promise<Running> {
	await world.sql`UPDATE mailboxes SET imap_port = ${world.mail.stuckPort} WHERE id = ${mailbox}`;
	const call = new Running(agent.call('list_folders', { mailbox_id: mailbox }));
	await world.mail.stuck(++stuck);
	return call;
}

/** An authorization the person allowed, but the client has not exchanged yet. */
async function consented(person: Person, agent: Agent, mailbox: string): Promise<Record<string, string>> {
	const verifier = 'v'.repeat(50);
	const to = new URL(world.url + '/oauth/authorize');
	to.search = new URLSearchParams({
		response_type: 'code',
		client_id: agent.clientId,
		redirect_uri: agent.redirectUrl,
		code_challenge: createHash('sha256').update(verifier).digest('base64url'),
		code_challenge_method: 'S256'
	}).toString();
	const code = (await consent(person, to, [mailbox])).searchParams.get('code')!;
	return { grant_type: 'authorization_code', client_id: agent.clientId, redirect_uri: agent.redirectUrl, code, code_verifier: verifier };
}

it('shuts an account out at once, and lets it in again', { timeout: 60_000 }, async () => {
	let jean = await world.person();
	const { id, email, password } = jean;
	const box = await jean.mailbox('Work');
	const agent = await jean.agent(box);
	const code = await consented(jean, agent, box);
	const [stream, call, adminStream] = [
		new Running(jean.watch()),
		await slowCall(agent, box),
		new Running(world.admin.watch())
	];

	expect(await refused(jean.accounts.disableAccount({ id }), Code.PermissionDenied)).toContain('only an admin');
	expect((await world.admin.accounts.disableAccount({ id })).account!.disabledAt).toBeDefined();

	// Refused at once.
	expect(await refused(jean.accounts.getMe({}), Code.Unauthenticated)).toContain('please sign in');
	expect(await world.mcpStatus(agent.access)).toBe(401);
	const refresh = { grant_type: 'refresh_token', refresh_token: agent.refresh, client_id: agent.clientId };
	for (const grant of [refresh, code]) expect((await form(world.url + '/oauth/token', grant)).answer.error).toBe('invalid_grant');

	// Cut within seconds; nobody else is.
	expect(await stream.cut()).toContain('please sign in');
	expect(await call.cut()).toContain('access token is invalid');
	expect(await adminStream.ended()).toBeUndefined();

	// Signing in: only the owner learns why.
	const stranger = new Browser(world.url);
	const signIn = (email: string, password: string, code: Code) => refused(stranger.accounts.signIn({ email, password }), code);
	expect(await signIn(email, password, Code.PermissionDenied)).toContain('disabled');
	expect(await signIn(email, 'wrong', Code.Unauthenticated)).toBe(
		await signIn('nobody@example.test', 'wrong', Code.Unauthenticated)
	);

	// Everything ended in the database too. Rows that a request under way left behind
	// are refused while disabled, and gone after enabling.
	const left = async () =>
		(
			await world.sql`SELECT (SELECT count(*) FROM sessions WHERE account_id = ${id})::int
			+ (SELECT count(*) FROM oauth_tokens t JOIN connections c ON c.id = t.connection_id WHERE c.account_id = ${id})::int
			+ (SELECT count(*) FROM oauth_codes k JOIN connections c ON c.id = k.connection_id WHERE c.account_id = ${id})::int AS n`
		)[0]!.n as number;
	expect(await left()).toBe(0);
	const hash = createHash('sha256').update('late').digest();
	await world.sql`INSERT INTO sessions VALUES (${hash}, ${id}, now(), now() + interval '1 hour')`;
	await world.sql`INSERT INTO oauth_tokens SELECT ${hash}, id, 'access', id, now() + interval '1 hour' FROM connections WHERE account_id = ${id} LIMIT 1`;
	stranger.cookie = 'mailgate_session=late';
	await refused(stranger.accounts.getMe({}), Code.Unauthenticated);
	expect(await world.mcpStatus('late')).toBe(401);

	// Enabled again: the person and their things are back, old access is not.
	await world.admin.accounts.enableAccount({ id });
	expect(await left()).toBe(0);
	await refused(jean.accounts.getMe({}), Code.Unauthenticated);
	expect(await world.mcpStatus(agent.access)).toBe(401);
	jean = await world.signIn(email, password);
	await jean.mailboxes.getMailbox({ id: box });
	const { connections } = await jean.connections.listConnections({});
	expect(connections.map((c) => c.revokedAt)).toEqual([undefined]);
});

it('ends the other sessions with a new password, and agents if asked to', { timeout: 60_000 }, async () => {
	const here = await world.person();
	const { email, password } = here;
	const there = await world.signIn(email, password);
	const box = await here.mailbox('Work');
	const agent = await here.agent(box);
	const [hereStream, thereStream] = [new Running(here.watch()), new Running(there.watch())];
	const call = await slowCall(agent, box);

	// Without the choice: the other browser ends, this one and the agent go on.
	const next = 'a new long password';
	await here.accounts.changePassword({ currentPassword: password, newPassword: next });
	await refused(there.accounts.getMe({}), Code.Unauthenticated);
	expect(await thereStream.cut()).toContain('please sign in');
	await here.accounts.getMe({});
	expect(await world.mcpStatus(agent.access)).toBe(200);
	expect(await hereStream.ended()).toBeUndefined();
	expect(await call.ended()).toBeUndefined();

	// With it. A wrong password ends nothing.
	const change = (currentPassword: string) =>
		here.accounts.changePassword({ currentPassword, newPassword: next + '!', endConnections: true });
	expect(await refused(change('wrong'), Code.InvalidArgument)).toContain('current password is wrong');
	expect(await world.mcpStatus(agent.access)).toBe(200);
	await change(next);
	expect(await world.mcpStatus(agent.access)).toBe(401);
	expect(await call.cut()).toContain('access token is invalid');
	const { connections } = await here.connections.listConnections({});
	expect(connections.map((c) => c.revokedAt !== undefined)).toEqual([true]);
	expect(await hereStream.ended()).toBeUndefined();

	// Signing out ends the stream of another tab.
	await here.accounts.signOut({});
	expect(await hereStream.cut()).toContain('please sign in');
});

// At the end: the admin of this world is out then.
it('keeps the last admin', async () => {
	const [one, id] = [world.admin, world.admin.id];
	const last = 'last account that can manage others';
	const disable = (who: Person, id: string, code: Code) => refused(who.accounts.disableAccount({ id }), code);
	expect(await disable(one, id, Code.FailedPrecondition)).toContain(last);
	expect(await disable(one, crypto.randomUUID(), Code.NotFound)).toContain('no such account');
	expect(await refused(one.accounts.enableAccount({ id }), Code.FailedPrecondition)).toContain('not disabled');

	// With a second admin the first may go; then the second is the last.
	const two = await world.person(undefined, true);
	await one.accounts.disableAccount({ id });
	expect(await refused(one.accounts.listAccounts({}), Code.Unauthenticated)).toContain('please sign in');
	expect(await disable(two, id, Code.FailedPrecondition)).toContain('already disabled');
	expect(await disable(two, two.id, Code.FailedPrecondition)).toContain(last);
});
