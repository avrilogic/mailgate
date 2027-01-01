import { afterAll, beforeAll, expect, it } from 'vitest';
import { Topic } from '../../src/lib/gen/mailgate/v1/live_pb.js';
import { SendLevel } from '../../src/lib/gen/mailgate/v1/mailbox_pb.js';
import { Browser } from './client.js';
import { Running, World } from './world.js';

let world: World;
beforeAll(async () => void (world = await World.start()), 60_000);
afterAll(() => world?.stop());

// The web app speaks JSON; the other form of Connect carries the same.
it.each(['JSON', 'binary'])('tells an open page what changed, in %s', async (format) => {
	const jean = await world.person();
	const box = await jean.mailbox('Work');
	const agent = await jean.agent(box);
	const other = await world.person();

	const seen: string[] = [];
	const theirs: string[] = [];
	const page = new Browser(world.url, format === 'binary');
	page.cookie = jean.cookie;
	let headers = new Headers();
	const end = new AbortController();
	const open = page.fetch.bind(page);
	page.fetch = async (input, init) => {
		const res = await open(input, init);
		headers = res.headers;
		return res;
	};
	const streams = [
		new Running(page.watch((c) => seen.push(`${Topic[c.topic]} ${c.id}`), end.signal)),
		new Running(other.watch((c) => theirs.push(Topic[c.topic]), end.signal))
	];
	// The headers come before any change, so a page knows that it is connected.
	await world.until('the stream is open', () => headers.has('x-accel-buffering'));
	expect(headers.get('x-accel-buffering')).toBe('no');

	const d = await agent.tool('create_draft', { mailbox_id: box, to: ['a@friends.test'], text: 'x' });
	await jean.level(box, SendLevel.DRAFTS);
	const [connection] = (await jean.connections.listConnections({})).connections;
	await jean.connections.revokeConnection({ id: connection!.id, version: connection!.version });
	const wanted = [`DRAFT ${d.id}`, 'AUDIT ', `MAILBOX ${box}`, `CONNECTION ${connection!.id}`];
	await world.until('every change is told', () => wanted.every((change) => seen.includes(change)));
	expect(theirs).toEqual([]);
	end.abort();
	await Promise.all(streams.map((s) => s.cut()));
});
