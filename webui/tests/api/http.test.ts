// What the service answers below the typed client: statuses, bodies, headers.
import { Code } from '@connectrpc/connect';
import { connect, createServer, type AddressInfo, type Socket } from 'node:net';
import { describe, expect, inject, it } from 'vitest';
import { Browser, refused, signedIn } from './client.js';
import { ownSchema, startService } from './service.js';

const url = inject('url');

describe('a call of the API', async () => {
	const { cookie } = await signedIn();
	const getMe = '/mailgate.v1.AccountService/GetMe';
	const call = async (path: string, body: string, headers: Record<string, string> = {}) => {
		const res = await fetch(url + path, { method: 'POST', body, headers: { 'Content-Type': 'application/json', Cookie: cookie, ...headers } });
		const text = await res.text();
		return { status: res.status, type: res.headers.get('content-type'), text, json: () => JSON.parse(text) };
	};

	it('answers JSON as Connect has it', async () => {
		const res = await call(getMe, '{}');
		expect([res.status, res.type]).toEqual([200, 'application/json']);
		expect(res.json()).toEqual({
			account: { id: expect.any(String), email: inject('admin').email, name: 'Test admin', isAdmin: true, createdAt: expect.stringMatching(/^\d{4}-.*Z$/) }
		});
		// An older or newer web app may send a field the service does not know.
		expect((await call(getMe, '{"later":1}')).status).toBe(200);
		expect((await call(getMe, '{}', { 'Content-Type': 'application/json; charset=utf-8' })).status).toBe(200);
	});

	it('refuses with a code and a text', async () => {
		const res = await call(getMe, '{}', { Cookie: '' });
		expect([res.status, res.type]).toEqual([401, 'application/json']);
		expect(res.json()).toEqual({ code: 'unauthenticated', message: 'please sign in' });
		const missing = await call('/mailgate.v1.AccountService/DisableAccount', '{"id":"x"}');
		expect(missing.status).toBe(404);
		expect(missing.json()).toEqual({ code: 'not_found', message: 'there is nothing with the id "x"' });
	});

	it('refuses what is no call', async () => {
		for (const body of ['{', '{"id":1}', '"x"']) {
			const res = await call('/mailgate.v1.AccountService/DisableAccount', body);
			expect([res.status, res.json().code], body).toEqual([400, 'invalid_argument']);
		}
		expect((await call(getMe, '{}', { 'Content-Type': 'text/plain' })).status).toBe(415);
		for (const method of ['GET', 'PUT']) expect((await fetch(url + getMe, { method })).status, method).toBe(405);
		// 501 as Connect wants it now, or 404 as it did before.
		expect([404, 501]).toContain((await call('/mailgate.v1.AccountService/Nope', '{}')).status);
		// With the web app built in, it is the one to answer, and it only takes GET.
		expect([404, 405]).toContain((await call('/mailgate.v1.NopeService/Nope', '{}')).status);
	});

	it('refuses a body that is too large', async () => {
		const res = await call('/mailgate.v1.MailboxService/CreateMailbox', JSON.stringify({ password: 'x'.repeat(2 << 20) }));
		expect([res.status, res.json().code]).toEqual([429, 'resource_exhausted']);
	});

	it('ends a stream with its error', async () => {
		const res = await call('/mailgate.v1.LiveService/Watch', '\0\0\0\0\x02{}', { 'Content-Type': 'application/connect+json', Cookie: '' });
		expect([res.status, res.type]).toEqual([200, 'application/connect+json']);
		expect(res.text[0]).toBe('\x02');
		expect(JSON.parse(res.text.slice(5))).toEqual({ error: { code: 'unauthenticated', message: 'please sign in' } });
	});

	it('works in binary too', async () => {
		const b = new Browser(url, true);
		const { account } = await b.accounts.signIn(inject('admin'));
		expect(account!.email).toBe(inject('admin').email);
		await refused(b.accounts.disableAccount({ id: 'x' }), Code.NotFound);
	});
});

it('sets a cookie for 30 days, and takes it back', async () => {
	const b = await signedIn();
	const attributes = () => b.setCookie.split('; ').slice(1).sort();
	expect(attributes()).toEqual(['HttpOnly', 'Max-Age=2592000', 'Path=/', 'SameSite=Lax']);
	await b.accounts.signOut({});
	expect(b.setCookie).toMatch(/^mailgate_session=;/);
	expect(attributes()).toEqual(['HttpOnly', 'Max-Age=0', 'Path=/', 'SameSite=Lax']);
});

it('refuses a page of a neighbour site, and lets in what sends no origin', async () => {
	const { cookie } = await signedIn();
	const status = async (headers: Record<string, string>, path = '/mailgate.v1.AccountService/GetMe') =>
		(await fetch(url + path, { method: 'POST', body: '{}', headers: { 'Content-Type': 'application/json', Cookie: cookie, ...headers } })).status;
	expect(await status({})).toBe(200);
	expect(await status({ Origin: url })).toBe(200);
	expect(await status({ 'Sec-Fetch-Site': 'none' })).toBe(200);
	expect(await status({ 'Sec-Fetch-Site': 'same-site' })).toBe(403);
	// Agents come from anywhere: these paths use no cookie.
	const elsewhere = { Origin: 'https://agent.test', 'Sec-Fetch-Site': 'cross-site' };
	expect(await status(elsewhere, '/mcp')).toBe(401);
	for (const path of ['/oauth/register', '/oauth/token', '/oauth/revoke']) expect([400, 401], path).toContain(await status(elsewhere, path));
});

it('is not ready without its database, but lives', { timeout: 60_000 }, async () => {
	const schema = await ownSchema();
	const real = new URL(schema.url);
	// A way to the database that the test can cut.
	const open = new Set<Socket>();
	let cut = false;
	const way = createServer((here) => {
		if (cut) return void here.destroy();
		const there = connect(Number(real.port || 5432), real.hostname);
		for (const [from, to] of [
			[here, there],
			[there, here]
		] as const) {
			open.add(from);
			from.on('error', () => {}).on('close', () => (to.destroy(), open.delete(from)));
			from.pipe(to);
		}
	});
	await new Promise<void>((done) => way.listen(0, '127.0.0.1', done));
	const detour = new URL(schema.url);
	detour.host = `127.0.0.1:${(way.address() as AddressInfo).port}`;
	const service = await startService({ MAILGATE_DATABASE_URL: detour.href });
	try {
		const probe = async (path: string) => {
			const res = await fetch(service.url + path);
			return `${res.status} ${(await res.text()).trim()}`;
		};
		expect(await probe('/readyz')).toBe('200 ok');
		cut = true;
		for (const socket of open) socket.destroy();
		expect(await probe('/readyz')).toBe('503 database unavailable');
		expect(await probe('/healthz')).toBe('200 ok');
		cut = false;
		await expect.poll(() => probe('/readyz'), { timeout: 10_000 }).toBe('200 ok');
	} finally {
		await service.kill();
		for (const socket of open) socket.destroy();
		way.close();
		await schema.drop();
	}
});

// Only a program with the web app built in has these.
const built = (await fetch(url + '/')).ok;
describe.skipIf(!built)('the web app', () => {
	it('is there on every path that is nothing else', async () => {
		for (const path of ['/', '/mailboxes/1']) {
			const res = await fetch(url + path);
			expect([res.status, res.headers.get('cache-control')], path).toEqual([200, 'no-cache']);
			expect(await res.text()).toMatch(/<!doctype html>/i);
		}
		const post = await fetch(url + '/', { method: 'POST' });
		expect([post.status, (await post.text()).trim()]).toEqual([405, 'method not allowed']);
		expect((await fetch(url + '/_app/immutable/old.js')).status).toBe(404);
	});
});
