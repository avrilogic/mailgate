// mailgate as the authorization server of its agents, answer by answer. The way
// an agent goes through it is in agent.test.ts.
import { createHash } from 'node:crypto';
import { expect, inject, it } from 'vitest';
import { form, newPerson, type Browser } from './client.js';
import { consent } from './world.js';

const url = inject('url');
const callback = 'https://app.example.test/cb';
const verifier = 'v'.repeat(50);
const challenge = createHash('sha256').update(verifier).digest('base64url');
const basic = (id: string, secret: string) => ({ Authorization: 'Basic ' + Buffer.from(`${id}:${secret}`).toString('base64') });

/** Every answer may be read by a page of any site and is kept nowhere. */
function expectOpen(headers: Headers, cached = false) {
	expect(headers.get('access-control-allow-origin')).toBe('*');
	expect(headers.get('access-control-allow-methods')).toBe('GET, POST, OPTIONS');
	expect(headers.get('access-control-allow-headers')).toBe('Authorization, Content-Type, MCP-Protocol-Version');
	if (!cached) expect([headers.get('content-type'), headers.get('cache-control')]).toEqual(['application/json', 'no-store']);
}

async function register(metadata: unknown) {
	const res = await fetch(url + '/oauth/register', {
		method: 'POST',
		headers: { 'Content-Type': 'application/json' },
		body: typeof metadata === 'string' ? metadata : JSON.stringify(metadata)
	});
	expectOpen(res.headers);
	return { status: res.status, answer: await res.json() };
}

const authorization = (client_id: string, more: Record<string, string> = {}) =>
	`${url}/oauth/authorize?` +
	new URLSearchParams({
		response_type: 'code',
		client_id,
		redirect_uri: callback,
		code_challenge: challenge,
		code_challenge_method: 'S256',
		state: 's 1',
		...more
	});

it('says where everything is', async () => {
	for (const path of ['', '/mcp']) {
		const res = await fetch(`${url}/.well-known/oauth-protected-resource${path}`);
		expect(res.status).toBe(200);
		expectOpen(res.headers);
		expect(await res.json()).toEqual({
			resource: url + '/mcp',
			authorization_servers: [url],
			scopes_supported: ['mail'],
			bearer_methods_supported: ['header'],
			resource_name: 'mailgate'
		});
	}
	const res = await fetch(url + '/.well-known/oauth-authorization-server');
	expect(res.status).toBe(200);
	expectOpen(res.headers);
	expect(await res.json()).toEqual({
		issuer: url,
		authorization_endpoint: url + '/oauth/authorize',
		token_endpoint: url + '/oauth/token',
		registration_endpoint: url + '/oauth/register',
		revocation_endpoint: url + '/oauth/revoke',
		scopes_supported: ['mail'],
		response_types_supported: ['code'],
		response_modes_supported: ['query'],
		grant_types_supported: ['authorization_code', 'refresh_token'],
		code_challenge_methods_supported: ['S256'],
		token_endpoint_auth_methods_supported: ['none', 'client_secret_post', 'client_secret_basic'],
		revocation_endpoint_auth_methods_supported: ['none', 'client_secret_post', 'client_secret_basic'],
		authorization_response_iss_parameter_supported: true,
		client_id_metadata_document_supported: false,
		service_documentation: url + '/'
	});
	// Clients try these too; only a clean no sends them on.
	for (const path of ['/.well-known/oauth-authorization-server/mcp', '/.well-known/openid-configuration']) {
		const res = await fetch(url + path);
		const body = await res.text();
		expect(res.ok && body.startsWith('{'), path).toBe(false);
	}
});

it('lets pages of other sites ask first', async () => {
	const paths = ['/.well-known/oauth-protected-resource', '/.well-known/oauth-protected-resource/mcp', '/.well-known/oauth-authorization-server'];
	for (const path of [...paths, '/oauth/register', '/oauth/token', '/oauth/revoke']) {
		const headers = { Origin: 'https://agent.test', 'Access-Control-Request-Method': 'POST' };
		const res = await fetch(url + path, { method: 'OPTIONS', headers });
		expect(res.status, path).toBe(204);
		expectOpen(res.headers, true);
	}
});

it('sends an agent without a token there', async () => {
	const ask = async (headers: Record<string, string>, method = 'POST') => {
		const body = method === 'POST' ? '{}' : undefined;
		const res = await fetch(url + '/mcp', { method, body, headers: { 'Content-Type': 'application/json', ...headers } });
		return [res.status, res.headers.get('www-authenticate'), (await res.text()).trim()];
	};
	const where = `resource_metadata="${url}/.well-known/oauth-protected-resource/mcp", scope="mail"`;
	expect(await ask({})).toEqual([401, `Bearer ${where}`, 'no bearer token']);
	expect(await ask({}, 'GET')).toEqual([401, `Bearer ${where}`, 'no bearer token']);
	expect(await ask({ Authorization: 'Bearer nope' })).toEqual([401, `Bearer error="invalid_token", ${where}`, 'invalid token']);
});

it('registers clients, with and without a secret', async () => {
	const open = await register({ client_name: ' App ', redirect_uris: [callback], token_endpoint_auth_method: 'none' });
	const answer = {
		client_id: expect.stringMatching(/^[A-Z2-7]{26}$/),
		client_id_issued_at: expect.any(Number),
		client_name: 'App',
		redirect_uris: [callback],
		token_endpoint_auth_method: 'none',
		grant_types: ['authorization_code', 'refresh_token'],
		response_types: ['code']
	};
	expect(open).toEqual({ status: 201, answer });
	expect(Math.abs(open.answer.client_id_issued_at - Date.now() / 1000)).toBeLessThan(60);
	expect(await register({ redirect_uris: ['http://localhost:1/cb', 'com.example.app:/cb'] })).toEqual({
		status: 201,
		answer: {
			...answer,
			client_name: 'Unnamed client',
			redirect_uris: ['http://localhost:1/cb', 'com.example.app:/cb'],
			token_endpoint_auth_method: 'client_secret_basic',
			client_secret: expect.stringMatching(/^[A-Z2-7]{26}$/),
			client_secret_expires_at: 0
		}
	});
});

it('refuses a registration that makes no sense', async () => {
	const redirect_uris = [callback];
	for (const [metadata, error, error_description] of [
		['x', 'invalid_client_metadata', 'the body must be JSON client metadata'],
		['', 'invalid_client_metadata', 'the body must be JSON client metadata'],
		[{}, 'invalid_redirect_uri', 'give 1 to 10 redirect URIs'],
		[{ redirect_uris: Array(11).fill(callback) }, 'invalid_redirect_uri', 'give 1 to 10 redirect URIs'],
		[{ redirect_uris: ['http://a.test/cb'] }, 'invalid_redirect_uri', 'plain http is allowed for localhost only, not "http://a.test/cb"'],
		[{ redirect_uris: ['javascript:x'] }, 'invalid_redirect_uri', 'scheme "javascript" is not allowed'],
		[{ redirect_uris: ['app:/cb'] }, 'invalid_redirect_uri', 'a custom scheme must be a reverse domain name such as com.example.app, not "app"'],
		[{ redirect_uris: [callback + '#x'] }, 'invalid_redirect_uri', `"${callback}#x" is not a valid redirect URI`],
		[{ redirect_uris, grant_types: ['password'] }, 'invalid_client_metadata', 'grant type "password" is not supported'],
		[{ redirect_uris, response_types: ['token'] }, 'invalid_client_metadata', 'response type "token" is not supported'],
		[
			{ redirect_uris, token_endpoint_auth_method: 'private_key_jwt' },
			'invalid_client_metadata',
			'token_endpoint_auth_method must be none, client_secret_post or client_secret_basic'
		]
	] as const)
		expect(await register(metadata), JSON.stringify(metadata)).toEqual({ status: 400, answer: { error, error_description } });
});

it('shows a problem with the client, and sends every other one back to it', async () => {
	const { answer } = await register({ redirect_uris: [callback], token_endpoint_auth_method: 'none' });
	const open = async (id: string, more: Record<string, string> = {}) => {
		const res = await fetch(authorization(id, more), { redirect: 'manual' });
		return { status: res.status, to: res.headers.get('location'), type: res.headers.get('content-type'), page: await res.text() };
	};
	for (const [id, more, text] of [
		['made-up', {}, 'the application is not registered here; connect it again'],
		[answer.client_id, { redirect_uri: 'https://evil.test/<b>' }, 'is not registered for this client']
	] as const) {
		const shown = await open(id, more);
		expect([shown.status, shown.to, shown.type]).toEqual([400, null, 'text/html; charset=utf-8']);
		expect(shown.page).toContain('The application cannot connect');
		expect(shown.page).toContain(text);
		expect(shown.page).not.toContain('<b>');
	}
	for (const [more, error, error_description] of [
		[{ response_type: 'token' }, 'unsupported_response_type', 'only response_type=code is supported'],
		[{ code_challenge_method: 'plain' }, 'invalid_request', 'PKCE with code_challenge_method=S256 is required'],
		[{ code_challenge: '' }, 'invalid_request', 'PKCE with code_challenge_method=S256 is required'],
		[{ resource: 'https://other.test/mcp' }, 'invalid_target', `the only resource here is ${url}/mcp`],
		[{ scope: 'mail admin' }, 'invalid_scope', 'the only scope is mail']
	] as const) {
		const { status, to } = await open(answer.client_id, more);
		const back = new URL(to!);
		expect([status, back.origin + back.pathname]).toEqual([302, callback]);
		expect(Object.fromEntries(back.searchParams)).toEqual({ error, error_description, iss: url, state: 's 1' });
	}
	const long = new URL((await open(answer.client_id, { state: 'x'.repeat(501) })).to!);
	expect(long.searchParams.get('error_description')).toBe('state is too long');
	// What is asked may be less: one redirect URI, no scope, the resource with a slash.
	const fine = await open(answer.client_id, { redirect_uri: '', resource: url + '/mcp/' });
	expect([fine.status, fine.to]).toEqual([302, expect.stringMatching(/^\/oauth\/consent\?request=[0-9a-f-]{36}$/)]);
});

it('takes any port for an agent on the same machine', async () => {
	const { answer } = await register({ redirect_uris: ['http://127.0.0.1/cb'], token_endpoint_auth_method: 'none' });
	const status = async (redirect_uri: string) =>
		(await fetch(authorization(answer.client_id, { redirect_uri }), { redirect: 'manual' })).status;
	expect(await status('http://127.0.0.1:49152/cb')).toBe(302);
	expect(await status('http://127.0.0.1:49152/other')).toBe(400);
	expect(await status('http://localhost:49152/cb')).toBe(400);
});

it('goes back with a no if the person refuses', async () => {
	const { browser } = await newPerson();
	const { answer } = await register({ redirect_uris: [callback], token_endpoint_auth_method: 'none' });
	const res = await browser.fetch(authorization(answer.client_id));
	const id = new URL(res.headers.get('location')!, url).searchParams.get('request')!;
	const { redirectUrl } = await browser.connections.decideAuthorization({ id, allow: false });
	expect(Object.fromEntries(new URL(redirectUrl).searchParams)).toEqual({
		error: 'access_denied',
		error_description: 'the person refused access',
		iss: url,
		state: 's 1'
	});
});

/** A code the person allowed for this client. */
async function code(browser: Browser, client_id: string): Promise<string> {
	return (await consent(browser, authorization(client_id), [])).searchParams.get('code')!;
}

it('hands out tokens for a code, and takes them back', async () => {
	const { browser } = await newPerson();
	const { answer: client } = await register({ redirect_uris: [callback] });
	const secret = basic(client.client_id, client.client_secret);
	const token = (fields: Record<string, string>, headers = secret) => form(url + '/oauth/token', fields, headers);
	const grant = async () => ({
		grant_type: 'authorization_code',
		code: await code(browser, client.client_id),
		redirect_uri: callback,
		code_verifier: verifier
	});

	const fields = await grant();
	const good = await token(fields);
	expect(good.status).toBe(200);
	expectOpen(good.headers);
	expect(good.answer).toEqual({
		access_token: expect.stringMatching(/^[A-Z2-7]{26}$/),
		token_type: 'Bearer',
		expires_in: 3600,
		refresh_token: expect.stringMatching(/^[A-Z2-7]{26}$/),
		scope: 'mail'
	});

	const used = 'the authorization code is invalid, expired or used';
	for (const [wrong, error, error_description] of [
		[fields, 'invalid_grant', used],
		[{ ...(await grant()), code_verifier: 'w'.repeat(50) }, 'invalid_grant', 'code_verifier does not match the code_challenge'],
		[{ ...(await grant()), code_verifier: 'short' }, 'invalid_grant', 'code_verifier is missing or malformed'],
		[{ ...(await grant()), redirect_uri: 'https://other.test' }, 'invalid_grant', 'redirect_uri differs from the authorization request'],
		[{ grant_type: 'refresh_token', refresh_token: 'x' }, 'invalid_grant', 'the refresh token is invalid, expired or used'],
		[{ grant_type: 'password' }, 'unsupported_grant_type', 'grant_type must be authorization_code or refresh_token'],
		[{}, 'unsupported_grant_type', 'grant_type must be authorization_code or refresh_token']
	] as const) {
		const bad = await token(wrong);
		expect(bad.status).toBe(400);
		expectOpen(bad.headers);
		expect(bad.headers.get('www-authenticate')).toBeNull();
		expect(bad.answer).toEqual({ error, error_description });
	}

	// The client has to say who it is, in one of two ways.
	const refresh = { grant_type: 'refresh_token', refresh_token: good.answer.refresh_token! };
	for (const [headers, more, error_description] of [
		[{}, {}, 'unknown client'],
		[{}, { client_id: client.client_id }, 'client authentication failed'],
		[{}, { client_id: client.client_id, client_secret: 'x' }, 'client authentication failed'],
		[basic(client.client_id, 'x'), {}, 'client authentication failed']
	] as const) {
		const bad = await token({ ...refresh, ...more }, headers as typeof secret);
		expect([bad.status, bad.headers.get('www-authenticate')]).toEqual([401, 'Basic realm="mailgate"']);
		expect(bad.answer).toEqual({ error: 'invalid_client', error_description });
	}
	const posted = { client_id: client.client_id, client_secret: client.client_secret };
	const next = await token({ ...refresh, ...posted }, {} as typeof secret);
	expect(next.status).toBe(200);

	// Revoking: a token nobody knows is no error, a refresh token takes the others along.
	const revoke = (fields: Record<string, string>, headers = secret) => form(url + '/oauth/revoke', fields, headers);
	const unknown = await revoke({ token: 'x' });
	expect([unknown.status, unknown.answer]).toEqual([200, {}]);
	expectOpen(unknown.headers, true);
	const stranger = await revoke({ token: 'x', client_id: 'x' }, {} as typeof secret);
	expect([stranger.status, stranger.answer.error]).toEqual([401, 'invalid_client']);
	expect((await revoke({ token: next.answer.refresh_token! })).status).toBe(200);
	const mcp = await fetch(url + '/mcp', { method: 'POST', headers: { Authorization: `Bearer ${next.answer.access_token}` } });
	expect(mcp.status).toBe(401);
});
