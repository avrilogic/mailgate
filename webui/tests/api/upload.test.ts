import { Code } from '@connectrpc/connect';
import { execFile, spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { connect } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { promisify } from 'node:util';
import { afterAll, beforeAll, beforeEach, describe, expect, it } from 'vitest';
import { SendLevel } from '../../src/lib/gen/mailgate/v1/mailbox_pb.js';
import { refused } from './client.js';
import { blob, MB, ticket } from './files.js';
import { asSeen, World, type Agent, type Result } from './world.js';

const most = 15 * MB;

/** Adds a file that was uploaded to a draft. */
const attach = (agent: Agent, draft: Result, upload: { id: string }, more = {}) =>
	agent.tool('add_attachment', { ...asSeen(draft), upload_id: upload.id, ...more });

describe('an upload', () => {
	let world: World;
	beforeAll(async () => void (world = await World.start()), 60_000);
	afterAll(() => world?.stop());
	beforeEach(() => world.sql`DELETE FROM uploads`);

	// The way an agent goes: the command as it is, the largest file, then the mail itself.
	const shell = spawnSync('sh', ['-c', 'curl --version']).status === 0;
	it.skipIf(!shell)('goes with the curl command from the disk to the recipient', { timeout: 60_000 }, async () => {
		const jean = await world.person();
		const box = await jean.mailbox('Work');
		await jean.level(box, SendLevel.DIRECT);
		const agent = await jean.agent(box);
		const { data, sum } = blob(most);
		const dir = mkdtempSync(join(tmpdir(), 'mailgate-'));
		const file = join(dir, 'groß und lang.zip');
		writeFileSync(file, data);
		const k = await ticket(agent, { name: 'backup.zip', size: data.length, sha256: sum, content_type: 'application/zip' });
		expect(k.most).toBe(most);
		const env = { ...process.env, NO_PROXY: '127.0.0.1' };
		const { stdout } = await promisify(execFile)('sh', ['-c', k.curl.replace('FILE_PATH', file.replaceAll('\\', '/'))], { env });
		rmSync(dir, { recursive: true });
		expect(stdout).toContain(sum);

		let d = await agent.tool('create_draft', { mailbox_id: box, to: ['tax@advisor.test'], subject: 'Backup', text: 'Attached.' });
		d = await attach(agent, d, k);
		expect(d.attachments).toEqual([
			{ id: expect.any(String), name: 'backup.zip', type: 'application/zip', size: data.length, sha256: sum }
		]);
		expect(await world.rows('upload_chunks')).toBe(0);
		expect((await agent.tool('send_draft', asSeen(d))).state).toBe('sent');
		const mail = world.mail.sent.at(-1)!.data;
		const start = mail.indexOf('\r\n\r\n', mail.indexOf('name=backup.zip')) + 4;
		const encoded = mail.slice(start, mail.indexOf('\r\n--', start));
		expect(Buffer.from(encoded, 'base64').equals(data), 'the sent file is the same').toBe(true);
		expect(world.log()).not.toContain(k.token);
	});

	it('takes the announced file only, once, and in time', { timeout: 60_000 }, async () => {
		const jean = await world.person();
		const agent = await jean.agent(await jean.mailbox('Work'));
		const { data: small, sum } = blob(5000);
		const big = blob(most + 1).data;
		const status = async (token: string, data: Uint8Array<ArrayBuffer>, length = true) =>
			(await world.put(token, data, {}, length)).status;

		let k = await ticket(agent, { name: 'a.pdf' });
		expect(await status(k.token, big)).toBe(413);
		expect(await status(k.token, big, false), 'without a length').toBe(413);
		for (const token of ['', 'wrong', k.id]) expect(await status(token, small), token).toBe(404);

		// The same token may try again.
		k = await ticket(agent, { name: 'a.pdf', size: 5000, sha256: sum.toUpperCase() });
		const changed = small.slice();
		changed[77]! ^= 1;
		for (const data of [changed, small.slice(0, 4999), new Uint8Array()]) expect(await status(k.token, data)).toBe(422);

		// Broken off in the middle.
		const broken = connect(Number(new URL(world.url).port), '127.0.0.1');
		broken.write(`PUT /upload HTTP/1.1\r\nHost: x\r\nX-Upload-Token: ${k.token}\r\nContent-Length: 5000\r\n\r\nhalf`);
		const receiving = async () => (await world.sql`SELECT 1 FROM uploads WHERE state = 'receiving'`).length;
		await world.until('the transfer runs', async () => (await receiving()) === 1);
		expect(await status(k.token, small), 'while another one runs').toBe(409);
		broken.destroy();
		await world.until('the ticket is open again', async () => (await receiving()) === 0);
		expect(await world.rows('upload_chunks')).toBe(0);

		expect(await world.put(k.token, small)).toEqual({
			status: 201,
			answer: { upload_id: k.id, name: 'a.pdf', size: 5000, sha256: sum }
		});
		expect(await status(k.token, small), 'a second file').toBe(409);

		// A transfer that died with the service does not block the ticket.
		k = await ticket(agent, { name: 'a.pdf' });
		await world.sql`UPDATE uploads SET state = 'receiving', attempt = 1, receiving_since = now() - interval '11 minutes' WHERE id = ${k.id}`;
		await world.sql`INSERT INTO upload_chunks VALUES (${k.id}, 1, 0, 'old')`;
		expect(await world.put(k.token, small)).toMatchObject({ status: 201, answer: { sha256: sum } });

		k = await ticket(agent, { name: 'a.pdf' });
		await world.sql`UPDATE accounts SET disabled_at = now() WHERE id = ${jean.id}`;
		expect(await status(k.token, small), 'of a disabled account').toBe(404);
		await world.sql`UPDATE accounts SET disabled_at = NULL`;
		await world.sql`UPDATE uploads SET expires_at = now() - interval '1 second'`;
		expect(await status(k.token, small), 'expired').toBe(404);
		// The service cleans up when it starts, and then every five minutes.
		await world.restart();
		await world.until('expired uploads are deleted', async () => (await world.rows('uploads')) === 0);
		expect(await world.rows('upload_chunks')).toBe(0);

		for (let i = 0; i < 20; i++) await ticket(agent, { name: `${i}.pdf` });
		await expect(ticket(agent, { name: 'one more.pdf' })).rejects.toThrow('20 uploads');
	});

	it('gets onto one draft only, however many ask at once', { timeout: 60_000 }, async () => {
		const [jean, other] = [await world.person(), await world.person()];
		const box = await jean.mailbox('Work');
		const agent = await jean.agent(box);
		const write = () => agent.tool('create_draft', { mailbox_id: box, subject: 'x', text: 'x' });
		const { data, sum } = blob(200_000);
		const k = await ticket(agent, { name: 'a.pdf' });
		const d = await write();
		await expect(attach(agent, d, k)).rejects.toThrow('no file yet');

		const puts = await Promise.all(Array.from({ length: 20 }, () => world.put(k.token, data)));
		expect(puts.map((p) => p.status).sort()).toEqual([201, ...Array(19).fill(409)]);

		// Somebody else does not see it.
		const theirs = await other.mailbox('Theirs');
		const theirAgent = await other.agent(theirs);
		const theirDraft = await theirAgent.tool('create_draft', { mailbox_id: theirs, subject: 'x', text: 'x' });
		await expect(attach(theirAgent, theirDraft, k)).rejects.toThrow('no such upload');
		// A stale draft leaves the upload as it is.
		await expect(attach(agent, { ...d, version: d.version - 1 }, k)).rejects.toThrow('changed in the meantime');
		await expect(agent.tool('add_attachment', asSeen(d))).rejects.toThrow('exactly one');
		await expect(attach(agent, d, k, { data: 'aGk=', name: 'a' })).rejects.toThrow('exactly one');

		const drafts = await Promise.all(Array.from({ length: 20 }, write));
		const files = await world.rows('draft_files');
		const attached = await Promise.allSettled(drafts.map((x) => attach(agent, x, k, { name: 'Übersicht.pdf' })));
		const won = attached.filter((a) => a.status === 'fulfilled');
		expect(won).toHaveLength(1);
		expect(won[0]!.value.attachments[0]).toMatchObject({ name: 'Übersicht.pdf', type: 'application/pdf', sha256: sum });
		expect(await world.rows('draft_files')).toBe(files + 1);
	});

	it('has a page to pick the file, which loads nothing from elsewhere', async () => {
		const jean = await world.person();
		const agent = await jean.agent(await jean.mailbox('Work'));
		const k = await ticket(agent, { name: 'document.pdf' });
		const res = await fetch(k.page);
		const page = await res.text();
		expect(res.status).toBe(200);
		expect(res.headers.get('content-type')).toBe('text/html; charset=utf-8');
		expect(res.headers.get('referrer-policy')).toBe('no-referrer');
		expect(res.headers.get('cache-control')).toBe('no-store');
		expect(res.headers.get('content-security-policy')).toMatch(/^default-src 'none'/);
		expect(page).not.toMatch(/\{\{|https?:\/\//);
		// The picked file brings its own name and type.
		const picked = { 'X-Upload-Name': encodeURIComponent('Foto Übersicht.jpg'), 'Content-Type': 'image/jpeg' };
		const put = await world.put(k.token, new TextEncoder().encode('jpeg'), picked);
		expect(put).toMatchObject({ status: 201, answer: { name: 'Foto Übersicht.jpg' } });
		const post = await fetch(world.url + '/upload', { method: 'POST' });
		expect([post.status, post.headers.get('allow')]).toEqual([405, 'GET, HEAD, PUT']);
	});
});

// Another limit counts everywhere, and what the mail server does not take is said
// before anybody approves it.
describe('the largest attachment', () => {
	let world: World;
	beforeAll(async () => void (world = await World.start({}, { maxMessage: 10 * MB })), 60_000);
	afterAll(() => world?.stop());

	it('is what the admin says, at once and everywhere', { timeout: 90_000 }, async () => {
		const jean = await world.person();
		const box = await jean.mailbox('Work');
		const agent = await jean.agent(box);

		// The server says 15 MB; an admin sets 22 while the agent is connected.
		const set = (who: { admin: typeof jean.admin }, version: number, maxAttachmentMb?: number) =>
			who.admin.updateSettings({ version: BigInt(version), settings: { maxAttachmentMb } });
		await refused(set(jean, 0, 22), Code.PermissionDenied);
		expect(await refused(set(world.admin, 0, 101), Code.InvalidArgument)).toContain('1 to 100 MB');
		await set(world.admin, 0, 22);
		for (const old of [0, 7]) await refused(set(world.admin, old, 23), Code.Aborted);
		expect(await world.admin.admin.getPlatform({})).toMatchObject({
			settings: { maxAttachmentMb: 22 },
			defaultSettings: { maxAttachmentMb: 15 },
			settingsVersion: 1n
		});

		const said = await agent.descriptions();
		expect(said.create_upload).toContain('up to 22 MB');
		expect(said.add_attachment).toContain('at most 22 MB, 22 MB per draft');
		expect(said.get_attachment).toContain('At most 15 MB');
		expect(await (await fetch(world.url + '/upload')).text()).toContain(`Number('${22 * MB}')`);

		const upload = async (size: number) => {
			const k = await ticket(agent, { name: 'a.bin' });
			expect(k.most).toBe(22 * MB);
			return { ...k, ...(await world.put(k.token, blob(size).data)) };
		};
		const over = await upload(22 * MB + 1);
		expect(over.status).toBe(413);
		expect(over.answer.error).toContain('22 MB');

		const send = async (size: number) => {
			const d = await agent.tool('create_draft', { mailbox_id: box, to: ['tax@advisor.test'], subject: 'x', text: 'x' });
			return agent.tool('send_draft', asSeen(await attach(agent, d, await upload(size))));
		};
		// With approval: refused at once, and nothing waits for the owner.
		const reason = 'the mail server takes at most 10.0 MB';
		await expect(send(22 * MB)).rejects.toThrow(reason);
		expect(await world.sql`SELECT 1 FROM drafts WHERE state <> 'draft'`).toHaveLength(0);
		// Without: failed with the reason, and nothing left.
		await jean.level(box, SendLevel.DIRECT);
		const failed = await send(22 * MB);
		expect(failed.state).toBe('failed');
		expect(failed.last_error).toContain(reason);
		expect(world.mail.sent).toHaveLength(0);
		// What fits still goes.
		expect((await send(5 * MB)).state).toBe('sent');
		// Empty again: the server's default counts.
		await set(world.admin, 1);
		expect((await ticket(agent, { name: 'a.bin' })).most).toBe(most);
	});
});
