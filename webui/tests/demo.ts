// mailgate with sample data, for the screenshots in docu/images
// (scripts/screenshots.mjs). It needs a backend with the web app built in and the
// database for tests (tests/api/service.ts). From the root of the repository:
//
//   MAILGATE_BIN=backend/target/debug/mailgate node webui/tests/demo.ts <dir>
//
// It serves on 127.0.0.1:8899, writes the sign-in into <dir>/signin and then
// <dir>/ready, and ends when the file <dir>/stop appears, or after 30 minutes.
import { existsSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { runnerImport } from 'vite';

const dir = resolve(process.argv[2] ?? '');
if (!process.argv[2]) throw new Error('name a folder: node webui/tests/demo.ts <dir>');
mkdirSync(join(dir, 'files'), { recursive: true });
for (const name of ['signin', 'ready', 'stop']) rmSync(join(dir, name), { force: true });

// Through vite, because the generated code is more than types.
const load = async <T>(path: string) => (await runnerImport<T>(join(import.meta.dirname, path), { configFile: false, logLevel: 'error' })).module;
const { World, asSeen } = await load<typeof import('./api/world.js')>('api/world.ts');
const { SendLevel } = await load<typeof import('../src/lib/gen/mailgate/v1/mailbox_pb.js')>('../src/lib/gen/mailgate/v1/mailbox_pb.ts');

const world = await World.start({ MAILGATE_FILES_DIR: join(dir, 'files') }, { port: 8899, admin: ['jean@example.test', 'Jean'] });
try {
	const jean = world.admin;
	writeFileSync(join(dir, 'signin'), `${jean.email}\n${jean.password}\n`, { mode: 0o600 });

	const mail = (from: string, subject: string, date: string, id: string, text: string) =>
		world.mail.add(
			'INBOX',
			[`From: ${from}`, 'To: jean@example.test', `Subject: ${subject}`, `Date: ${date}`, `Message-ID: <${id}>`, 'Content-Type: text/plain', '', text, ''].join('\r\n')
		);
	mail('Anna Berg <anna@friends.test>', 'Dinner on Friday?', 'Tue, 15 Dec 2026 09:12:00 +0100', 'd1@friends.test', 'Hi Jean, are you free on Friday evening? Anna');
	mail('Northwind Bank <info@bank.test>', 'Your December statement', 'Tue, 15 Dec 2026 08:03:00 +0100', 's1@bank.test', 'Your statement is ready.');
	mail('Tom Weber <tom@work.test>', 'Quarterly numbers', 'Mon, 14 Dec 2026 17:40:00 +0100', 'q1@work.test', 'Could you send me the numbers by Wednesday?');

	const work = await jean.mailbox('Work');
	await jean.level(work, SendLevel.ALLOWLIST, { allowlist: ['*@work.test'] });
	const personal = await jean.mailbox('Private');
	const agent = await jean.agent(work, personal);
	await world.sql`UPDATE connections SET name = 'Claude'`;

	const send = async (mailbox_id: string, to: string, subject: string, text: string) =>
		agent.tool('send_draft', asSeen(await agent.tool('create_draft', { mailbox_id, to: [to], subject, text })));
	await agent.tool('list_mailboxes');
	await agent.tool('search_messages', { mailbox_id: personal, folder: 'INBOX', subject: 'dinner' });
	await send(personal, 'anna@friends.test', 'Re: Dinner on Friday?', 'Hi Anna,\n\nFriday works for me. 7 pm at the usual place?\n\nJean');
	await send(work, 'tom@work.test', 'Re: Quarterly numbers', 'Hi Tom,\n\nhere are the numbers for Q4. Revenue is up 12 %.\n\nJean');
	const { id, version } = await send(work, 'boss@corp.test', 'I quit', 'I quit.');
	await jean.drafts.rejectDraft({ id, version: BigInt(version), note: 'Not today.' });

	writeFileSync(join(dir, 'ready'), '');
	console.log('demo on', world.url);
	for (const end = Date.now() + 30 * 60_000; Date.now() < end && !existsSync(join(dir, 'stop')); )
		await new Promise((done) => setTimeout(done, 1000));
} finally {
	await world.stop();
}
