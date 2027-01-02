// specs/005-share-links: files too large for a mail go out as a link.
import { mkdtempSync, readdirSync, rmSync } from 'node:fs';
import { connect } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterAll, beforeAll, expect, it } from 'vitest';
import { SendLevel } from '../../src/lib/gen/mailgate/v1/mailbox_pb.js';
import { blob, MB, sha256, ticket } from './files.js';
import { asSeen, World, type Agent, type Person, type Result } from './world.js';

const dir = mkdtempSync(join(tmpdir(), 'mailgate-files-'));
const files = () => readdirSync(dir).length;

let world: World;
let jean: Person;
let box: string;
let agent: Agent;

// Everything over 1 MB goes out as a link.
beforeAll(async () => {
	world = await World.start({ MAILGATE_FILES_DIR: dir });
	await world.admin.admin.updateSettings({ settings: { maxAttachmentMb: 1, shareLinks: true, spaceGb: 2 } });
	jean = await world.person();
	box = await jean.mailbox('Work');
	await jean.level(box, SendLevel.DIRECT);
	agent = await jean.agent(box);
}, 60_000);
afterAll(async () => {
	await world?.stop();
	rmSync(dir, { recursive: true, force: true });
});

/** A draft with a file that goes out as a link. */
async function withFile(name: string, text: string, data: Uint8Array<ArrayBuffer>): Promise<Result> {
	const k = await ticket(agent, { name, size: data.length });
	expect(k.most).toBe(2 ** 31);
	expect((await world.put(k.token, data)).status).toBe(201);
	const content = { to: ['tax@advisor.test'], subject: 'Backup', text, html: `<p>${text}</p>` };
	const d = await agent.tool('create_draft', { mailbox_id: box, ...content });
	const attached = await agent.tool('add_attachment', { ...asSeen(d), upload_id: k.id });
	expect(attached.attachments[0]).toMatchObject({ name, link: true });
	return attached;
}

const linkOf = async (draft: Result) => (await jean.draft(draft.id)).attachments[0]!.link!;

async function get(url: string, headers: Record<string, string> = {}) {
	const res = await fetch(url, { headers });
	return { status: res.status, headers: res.headers, data: new Uint8Array(await res.arrayBuffer()) };
}
const text = (data: Uint8Array) => new TextDecoder().decode(data);

/** The day in so many days, as YYYY-MM-DD. */
const dayIn = (days: number) => new Date(Date.now() + days * 86_400_000).toISOString().slice(0, 10);

/** Undoes quoted-printable. */
const plain = (raw: string) =>
	Buffer.from(
		raw.replace(/=\r\n/g, '').replace(/=([0-9A-F]{2})/g, (_, hex: string) => String.fromCharCode(parseInt(hex, 16))),
		'latin1'
	).toString();

// From the agent's file to the recipient's disk, and until the owner ends it.
it('sends a link that works until the owner ends it', { timeout: 60_000 }, async () => {
	expect((await agent.descriptions()).create_upload).toContain('up to 2 GB). A file over 1 MB goes out as a download link');
	const { data, sum } = blob(5 * MB);
	const d = await withFile('Büro & Backup.zip', 'Hallo, anbei das Backup.', data);
	expect([await world.rows('upload_chunks'), await world.rows('draft_files'), files()]).toEqual([0, 0, 1]);
	const sent = await agent.tool('send_draft', asSeen(d));
	expect(sent.state).toBe('sent');
	const raw = world.mail.sent.at(-1)!.data;
	expect(raw.length).toBeLessThan(10_000);
	const body = plain(raw);
	expect(body).toContain('Download: Büro & Backup.zip (5 MB)');
	expect(body).toContain('<b>Büro &amp; Backup.zip</b>');
	expect(body).toContain(`Verfügbar bis ${Number(dayIn(30).slice(8))}. `);
	expect(body).not.toContain('multipart/mixed');
	const link = body.match(/http:\/\/\S+\/f\/[A-Z2-7]{26}/)![0];

	// The page, and what only looks: nothing counts as a download.
	const page = await get(link);
	expect(page.status).toBe(200);
	expect(text(page.data)).toContain('<h1>Büro &amp; Backup.zip</h1>');
	expect(text(page.data)).not.toContain('{{');
	expect(page.headers.get('x-robots-tag')).toBe('noindex');
	expect(page.headers.get('cache-control')).toBe('private, no-cache');
	expect(page.headers.get('referrer-policy')).toBe('no-referrer');
	expect(page.headers.get('content-security-policy')).toMatch(/^default-src 'none'/);
	const head = await fetch(link + '/download', { method: 'HEAD' });
	expect([head.status, head.headers.get('content-length')]).toEqual([200, String(5 * MB)]);
	const end = await get(link + '/download', { Range: 'bytes=-10' });
	expect([end.status, end.headers.get('content-range')]).toEqual([206, `bytes ${5 * MB - 10}-${5 * MB - 1}/${5 * MB}`]);
	expect(end.data).toEqual(data.slice(-10));
	expect(await linkOf(d)).toMatchObject({ available: true, downloads: 0, url: link, lastDay: dayIn(30) });

	// Broken off, then the rest: one download.
	const first = await get(link + '/download', { Range: 'bytes=0-1999999' });
	expect(first.status).toBe(206);
	expect(first.headers.get('content-type')).toBe('application/octet-stream');
	expect(first.headers.get('x-accel-buffering')).toBe('no');
	expect(first.headers.get('content-security-policy')).toMatch(/^sandbox/);
	expect(first.headers.get('content-disposition')).toMatch(/^attachment; filename\*=utf-8''B%C3%BCro/);
	const etag = first.headers.get('etag')!;
	expect(etag).toBe(`"${sum}"`);
	// What went out is noted after the answer. The end noted before the beginning would count nothing.
	await world.until(
		'the first part is noted',
		async () => (await world.sql`SELECT 1 FROM shared_files WHERE served = ${2_000_000 + 10}`).length === 1
	);
	const rest = await get(link + '/download', { Range: 'bytes=2000000-', 'If-Range': etag });
	expect(rest.status).toBe(206);
	expect(sha256(Buffer.concat([first.data, rest.data]))).toBe(sum);
	await world.until(
		'the download counts',
		async () => (await world.sql`SELECT 1 FROM shared_files WHERE downloads = 1 AND downloaded_at IS NOT NULL`).length === 1
	);
	expect(await linkOf(d)).toMatchObject({ downloads: 1, lastDay: dayIn(7) });

	// The sent mail keeps its link until the owner ends it.
	await expect(agent.tool('delete_draft', asSeen(sent))).rejects.toThrow('stop sharing');
	const own = await jean.draft(d.id);
	const { draft } = await jean.drafts.stopSharing({ draftId: d.id, attachmentId: own.attachments[0]!.id });
	expect(draft!.attachments[0]!.link!.available).toBe(false);
	expect(draft!.attachments[0]!.link!.endedAt).toBeDefined();
	expect(files()).toBe(0);
	for (const gone of [link, link + '/download', world.url + '/f/WRONG']) {
		const res = await get(gone);
		expect([res.status, res.headers.get('content-type')], gone).toEqual([404, 'text/html; charset=utf-8']);
		expect(text(res.data)).toContain('no longer here');
	}
	await jean.drafts.deleteDraft({ id: d.id, version: own.version });
});

// Whatever happens to a file's owner, draft or transfer, no bytes stay behind, and
// there is never more than the space allows.
it('leaves no bytes behind, and keeps to its space', { timeout: 60_000 }, async () => {
	const { data } = blob(2 * MB);

	// A size nobody knows before the file is there.
	const k = await ticket(agent, { name: 'a.bin' });
	const unknown = await world.put(k.token, data, {}, false);
	expect(unknown.status).toBe(413);
	expect(unknown.answer.error).toContain('Content-Length');
	// Broken off in the middle: the file goes, and the token stays good.
	const broken = connect(Number(new URL(world.url).port), '127.0.0.1');
	broken.write(`PUT /upload HTTP/1.1\r\nHost: x\r\nX-Upload-Token: ${k.token}\r\nContent-Length: ${data.length}\r\n\r\nhalf`);
	await world.until(
		'the transfer takes its room',
		async () => (await world.sql`SELECT 1 FROM uploads WHERE file IS NOT NULL AND reserved = ${data.length}`).length === 1
	);
	broken.destroy();
	await world.until(
		'the ticket is open again',
		async () => (await world.sql`SELECT 1 FROM uploads WHERE state = 'open' AND file IS NULL AND reserved = 0`).length === 1
	);
	await world.until('the broken transfer leaves no file', () => files() === 0);

	// Room for three more files; ten come at once.
	const room = 2 ** 31 - 3 * data.length;
	await world.sql`UPDATE uploads SET state = 'receiving', receiving_since = now(), file = id, reserved = ${room} WHERE id = ${k.id}`;
	const tickets = [];
	for (let i = 0; i < 10; i++) tickets.push(await ticket(agent, { name: 'a.bin' }));
	const answers = await Promise.all(tickets.map(({ token }) => world.put(token, data)));
	expect(answers.map((a) => a.status).sort()).toEqual([201, 201, 201, ...Array(7).fill(507)]);
	for (const { answer } of answers.filter((a) => a.status === 507)) expect(answer.error).toContain('2 GB together');
	expect(files()).toBe(3);
	await expect(ticket(agent, { name: 'a.bin', size: data.length })).rejects.toThrow('no room');
	await world.sql`DELETE FROM uploads`;

	const [kept, expired, deleted, detached] = [
		await withFile('kept.bin', 'x', data),
		await withFile('expired.bin', 'x', data),
		await withFile('deleted.bin', 'x', data),
		await withFile('detached.bin', 'x', data)
	];
	const links = await Promise.all([kept, expired, deleted, detached].map(async (d) => (await linkOf(d)).url));
	await world.sql`UPDATE shared_files SET expires_at = now() - interval '2 minutes' WHERE name = 'expired.bin'`;
	await expect(agent.tool('send_draft', asSeen(expired))).rejects.toThrow('attach it again');
	await agent.tool('delete_draft', asSeen(deleted));
	await agent.tool('remove_attachment', { ...asSeen(detached), attachment_id: detached.attachments[0].id });
	// The service cleans up when it starts, and then every five minutes.
	await world.restart();
	await world.until('only the file that is kept stays', () => files() === 1);
	const status = async (url: string) => (await get(url)).status;
	expect(await Promise.all(links.map((link) => status(link + '/download')))).toEqual([200, 404, 404, 404]);
	await world.sql`UPDATE accounts SET disabled_at = now() WHERE id = ${jean.id}`;
	expect(await status(links[0]!), 'a disabled account shares nothing').toBe(404);
});
