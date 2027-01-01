import { afterAll, beforeAll, expect, it } from 'vitest';
import { SendLevel } from '../../src/lib/gen/mailgate/v1/mailbox_pb.js';
import { asSeen, bankMail, World } from './world.js';

let world: World;
beforeAll(async () => void (world = await World.start()), 60_000);
afterAll(() => world?.stop());

const count = (folder: string) => world.mail.messages(folder).length;

it('marks, moves and deletes messages', async () => {
	const jean = await world.person();
	const box = await jean.mailbox('Work');
	const uid = world.mail.add('INBOX', bankMail);
	const agent = await jean.agent(box);

	expect(await agent.tool('mark_message', { mailbox_id: box, uid, set: ['seen', 'flagged'] })).toEqual({ done: true });
	const { messages } = await agent.tool('search_messages', { mailbox_id: box });
	expect(messages[0].flags.sort()).toEqual(['flagged', 'seen']);
	await expect(agent.tool('mark_message', { mailbox_id: box, uid, set: ['deleted'] })).rejects.toThrow('unknown flag');
	await agent.tool('move_message', { mailbox_id: box, uid, to_folder: 'Archive' });
	expect([count('INBOX'), count('Archive')]).toEqual([0, 1]);
	const moved = (await agent.tool('search_messages', { mailbox_id: box, folder: 'Archive' })).messages[0].uid;
	await agent.tool('delete_message', { mailbox_id: box, folder: 'Archive', uid: moved });
	expect([count('Archive'), count('Trash')]).toEqual([0, 1]);
	await jean.level(box, SendLevel.READ);
	await expect(agent.tool('delete_message', { mailbox_id: box, folder: 'Trash', uid: 1 })).rejects.toThrow('reading only');
});

it('fetches, forwards and adds attachments', async () => {
	const jean = await world.person();
	const box = await jean.mailbox('Work');
	const uid = world.mail.add('INBOX', withPDF);
	const agent = await jean.agent(box);

	const { attachments } = await agent.tool('get_message', { mailbox_id: box, uid });
	// The size is the one in the mail, in base64.
	expect(attachments).toEqual([{ id: expect.any(String), name: 'invoice.pdf', type: 'application/pdf', size: 24 }]);
	const which = { mailbox_id: box, uid, attachment_id: attachments[0].id };
	const { content } = await agent.call('get_attachment', which);
	expect(content).toHaveLength(2);
	expect(content[1]).toMatchObject({
		type: 'resource',
		resource: { mimeType: 'application/pdf', blob: Buffer.from('%PDF-1.7 invoice').toString('base64') }
	});

	await jean.level(box, SendLevel.DIRECT);
	let d = await agent.tool('create_draft', { mailbox_id: box, to: ['tax@advisor.test'], subject: 'Invoice', text: 'Attached.' });
	d = await agent.tool('forward_attachment', { ...asSeen(d), ...which });
	d = await agent.tool('add_attachment', { ...asSeen(d), name: 'note.txt', data: Buffer.from('hello').toString('base64') });
	expect((await agent.tool('send_draft', asSeen(d))).state).toBe('sent');
	const { data } = world.mail.sent.at(-1)!;
	for (const part of ['invoice.pdf', 'JVBERi0xLjcgaW52b2ljZQ==', 'note.txt', 'aGVsbG8=', 'Content-Type: text/plain; charset=utf-8; name=note.txt'])
		expect(data).toContain(part);

	// The owner looks at a file before approving.
	const own = await jean.draft(d.id);
	const seen = await jean.drafts.getDraftAttachment({ draftId: d.id, attachmentId: own.attachments[1]!.id });
	expect(new TextDecoder().decode(seen.data)).toBe('hello');
});

const withPDF = [
	'From: Bank <info@bank.test>',
	'To: jean@example.test',
	'Subject: Invoice',
	'Date: Mon, 14 Dec 2026 10:00:00 +0000',
	'Message-ID: <9@bank.test>',
	'MIME-Version: 1.0',
	'Content-Type: multipart/mixed; boundary=B',
	'',
	'--B',
	'Content-Type: text/plain',
	'',
	'Your invoice.',
	'--B',
	'Content-Type: application/pdf',
	'Content-Disposition: attachment; filename="invoice.pdf"',
	'Content-Transfer-Encoding: base64',
	'',
	'JVBERi0xLjcgaW52b2ljZQ==',
	'--B--',
	''
].join('\r\n');
