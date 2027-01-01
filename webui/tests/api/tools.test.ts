// What an agent is told when it connects: the tools with their descriptions,
// schemas and hints, byte for byte apart from the order of keys. A connected
// agent keeps what it was told, so a change here has to be meant.
//
// To take a change over, run the program that is right and rewrite the snapshot:
//
//   MAILGATE_BIN=… npx vitest --run --project api tests/api/tools.test.ts -u
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { World, type Agent, type Result } from './world.js';

const folder = mkdtempSync(join(tmpdir(), 'mailgate-tools-'));
let world: World;
let agent: Agent;
beforeAll(async () => {
	// With reports, so that report_issue is there; nobody listens at the address.
	world = await World.start({
		MAILGATE_FILES_DIR: folder,
		MAILGATE_POSTGATE_URL: 'http://127.0.0.1:9',
		MAILGATE_POSTGATE_KEY: 'pgk_test'
	});
	agent = await (await world.person()).agent();
}, 60_000);
afterAll(async () => {
	await world?.stop();
	rmSync(folder, { recursive: true, force: true });
});

const version = '2025-06-18';

/** Sends one JSON-RPC message as it is. */
async function post(message: unknown, headers: Record<string, string> = {}) {
	const res = await fetch(world.url + '/mcp', {
		method: 'POST',
		headers: {
			Authorization: `Bearer ${agent.access}`,
			'Content-Type': 'application/json',
			Accept: 'application/json, text/event-stream',
			'MCP-Protocol-Version': version,
			...headers
		},
		body: typeof message === 'string' ? message : JSON.stringify(message)
	});
	const text = await res.text();
	return { status: res.status, type: res.headers.get('content-type'), text, json: () => JSON.parse(text) as Result };
}

const ask = async (method: string, params: unknown = {}) => (await post({ jsonrpc: '2.0', id: 1, method, params })).json().result as Result;
const hello = { protocolVersion: version, capabilities: {}, clientInfo: { name: 'test', version: '1' } };

/** The same JSON for the same meaning: sorted keys, and sorted lists where the order says nothing. */
function sorted(value: unknown, key = ''): unknown {
	if (Array.isArray(value)) {
		const list = value.map((v) => sorted(v));
		return key === 'required' || key === 'type' ? list.sort() : list;
	}
	if (value === null || typeof value !== 'object') return value;
	return Object.fromEntries(
		Object.entries(value)
			.sort(([a], [b]) => (a < b ? -1 : 1))
			.map(([k, v]) => [k, sorted(v, k)])
	);
}

async function tools(): Promise<Result[]> {
	const { tools } = await ask('tools/list');
	return (tools as Result[]).sort((a, b) => (a.name < b.name ? -1 : 1));
}

it('tells an agent what it always told', async () => {
	const { serverInfo, ...initialize } = await ask('initialize', hello);
	expect(serverInfo).toEqual({ name: 'mailgate', version: expect.any(String) });
	const plain = await tools();
	for (const tool of plain) expect(tool.description.length, tool.name).toBeGreaterThan(20);

	// Two tools say more once large files go out as links.
	await world.admin.admin.updateSettings({ settings: { shareLinks: true } });
	const withLinks = (await tools()).filter((tool, i) => JSON.stringify(tool) !== JSON.stringify(plain[i]));
	const told = { initialize, serverInfo: { name: serverInfo.name }, tools: plain, toolsWithLinks: withLinks };
	const text = JSON.stringify(sorted(told), null, '\t').replaceAll(world.url, 'https://mail.example.test');
	await expect(text + '\n').toMatchFileSnapshot('./tools.snap.json');
});

describe('the protocol below the tools', () => {
	it('answers in JSON, and needs no session', async () => {
		const res = await post({ jsonrpc: '2.0', id: 7, method: 'ping' });
		expect([res.status, res.type, res.json()]).toEqual([200, 'application/json', { jsonrpc: '2.0', id: 7, result: {} }]);
		expect((await post({ jsonrpc: '2.0', method: 'notifications/initialized' })).status).toBe(202);
	});

	it('speaks the version the agent speaks', async () => {
		for (const protocolVersion of ['2025-03-26', '2025-06-18', '2025-11-25'])
			expect((await ask('initialize', { ...hello, protocolVersion })).protocolVersion).toBe(protocolVersion);
		expect((await ask('initialize', { ...hello, protocolVersion: '1999-01-01' })).protocolVersion).toMatch(/^202\d-/);
	});

	it('takes an agent of any site, and only POST', async () => {
		const ping = { jsonrpc: '2.0', id: 7, method: 'ping' };
		expect((await post(ping, { Origin: 'https://agent.test', 'Sec-Fetch-Site': 'cross-site' })).status).toBe(200);
		expect((await post(ping, { 'Content-Type': 'text/plain' })).status).toBe(415);
		// The stream of the older protocol, which a client may try: a clear no.
		for (const method of ['GET', 'DELETE']) {
			const headers = { Authorization: `Bearer ${agent.access}`, Accept: 'text/event-stream' };
			expect((await fetch(world.url + '/mcp', { method, headers })).status, method).toBe(405);
		}
		expect((await post('{')).status).toBe(400);
	});

	it('takes a small file in base64, and no endless body', async () => {
		const ping = (size: number) => post({ jsonrpc: '2.0', id: 7, method: 'ping', params: { x: 'x'.repeat(size) } });
		expect((await ping(3 << 20)).status).toBe(200);
		expect((await ping(25 << 20)).status).toBe(413);
	});

	it('explains a wrong call so that the agent can correct it', async () => {
		const call = async (name: string, args: unknown) =>
			(await post({ jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name, arguments: args } })).json();
		expect((await call('nope', {})).error).toMatchObject({ code: -32602, message: expect.stringContaining('nope') });
		for (const [args, names] of [
			[{}, 'draft_id'],
			[{ draft_id: 1 }, 'draft_id'],
			[{ draft_id: 'x', more: 1 }, 'more']
		] as const)
			expect((await call('get_draft', args)).result).toEqual({
				isError: true,
				content: [{ type: 'text', text: expect.stringContaining(names) }]
			});
	});

	it('answers with the same thing as text and as data', async () => {
		const { content, structuredContent } = await agent.call('list_mailboxes');
		expect(structuredContent).toEqual({ mailboxes: [] });
		expect(content).toHaveLength(1);
		expect(JSON.parse((content[0] as { text: string }).text)).toEqual(structuredContent);
	});
});
