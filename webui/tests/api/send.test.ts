import { Code } from '@connectrpc/connect';
import { afterAll, beforeAll, expect, it } from 'vitest';
import { DraftState } from '../../src/lib/gen/mailgate/v1/draft_pb.js';
import { SendLevel } from '../../src/lib/gen/mailgate/v1/mailbox_pb.js';
import { refused } from './client.js';
import { asSeen, bankMail, World, type Result } from './world.js';

let world: World;
beforeAll(async () => void (world = await World.start()), 60_000);
afterAll(() => world?.stop());

const count = (folder: string) => world.mail.messages(folder).length;

it('writes a reply, and the person approves what is sent', async () => {
	const jean = await world.person();
	const work = await jean.mailbox('Work');
	const uid = world.mail.add('INBOX', bankMail);
	const agent = await jean.agent(work);
	const { sent } = world.mail;

	// A reply lands in Drafts, threaded and addressed.
	let d = await agent.tool('create_draft', { mailbox_id: work, text: 'Thanks!', reply_to: { uid } });
	expect(d.state).toBe('draft');
	expect(count('Drafts')).toBe(1);
	expect(await agent.tool('get_draft', { draft_id: d.id })).toMatchObject({
		subject: 'Re: Your statement',
		in_reply_to: '<1@bank.test>',
		to: ['info@bank.test']
	});
	// An update replaces the copy.
	const content = { to: ['info@bank.test'], subject: 'Re: Your statement' };
	d = await agent.tool('update_draft', { ...asSeen(d), ...content, text: 'Thanks a lot!' });
	expect(count('Drafts')).toBe(1);
	expect(world.mail.messages('Drafts')[0]!.raw).toContain('Thanks a lot!');

	// Sending waits; nothing leaves.
	d = await agent.tool('send_draft', asSeen(d));
	expect(d.state).toBe('waiting');
	expect(d.next).toContain('must approve it');
	expect(sent).toHaveLength(0);
	// A change withdraws the request.
	d = await agent.tool('update_draft', { ...asSeen(d), ...content, text: 'Thank you!' });
	expect(d.state).toBe('draft');
	d = await agent.tool('send_draft', asSeen(d));

	// The agent cannot approve; the owner can, with the version shown.
	const { id, version } = await jean.draft(d.id);
	await refused(jean.drafts.approveDraft({ id, version: 1n }), Code.Aborted);
	const approved = (await jean.drafts.approveDraft({ id, version })).draft!;
	expect(DraftState[approved.state]).toBe('SENT');
	expect(sent).toHaveLength(1);
	expect(sent[0]!.to).toEqual(['info@bank.test']);
	expect(sent[0]!.data).toContain('Thank you!');
	expect([count('Sent'), count('Drafts')]).toEqual([1, 0]);
	await refused(jean.drafts.approveDraft({ id, version: approved.version }), Code.FailedPrecondition);

	// Rejected with a note the agent can read.
	let r = await agent.tool('create_draft', { mailbox_id: work, to: ['boss@work.test'], subject: 'Quit', text: 'I quit.' });
	r = await agent.tool('send_draft', asSeen(r));
	await jean.drafts.rejectDraft({ id: r.id, version: (await jean.draft(r.id)).version, note: 'Not today.' });
	r = await agent.tool('get_draft', { draft_id: r.id });
	expect(r).toMatchObject({ state: 'rejected', decision_note: 'Not today.' });
	expect(sent).toHaveLength(1);
});

it('goes as far as the send level says', async () => {
	const jean = await world.person();
	const box = await jean.mailbox('Work');
	const agent = await jean.agent(box);
	const before = world.mail.sent.length;
	const left = () => world.mail.sent.length - before;
	const write = (...to: string[]) => agent.tool('create_draft', { mailbox_id: box, to, subject: 'Hi', text: 'x' });
	const send = (d: Result) => agent.tool('send_draft', asSeen(d));

	// Read only: no drafts.
	await jean.level(box, SendLevel.READ);
	await expect(write('a@friends.test')).rejects.toThrow('reading only');

	// Allowlist: listed recipients go out at once, others wait.
	await jean.level(box, SendLevel.ALLOWLIST, { allowlist: ['@friends.test', 'refuse@example.test'] });
	expect((await send(await write('anna@friends.test'))).state).toBe('sent');
	expect(left()).toBe(1);
	const b = await agent.tool('create_draft', { mailbox_id: box, to: ['anna@friends.test'], cc: ['boss@work.test'], subject: 'Hi', text: 'x' });
	expect((await send(b)).state).toBe('waiting');
	expect(left()).toBe(1);

	// The server refuses: failed with its reason, and only the owner tries again.
	const c = await send(await write('refuse@example.test'));
	expect(c.state).toBe('failed');
	expect(c.last_error).toContain('No such user');
	await expect(send(c)).rejects.toThrow('only a draft');
	const retried = await jean.drafts.retryDraft({ id: c.id, version: (await jean.draft(c.id)).version });
	expect(DraftState[retried.draft!.state]).toBe('FAILED');

	// Direct with a daily limit of 2: the third waits, the one of the allowlist counts too.
	await jean.level(box, SendLevel.DIRECT, { dailyLimit: 2 });
	expect((await send(await write('x@any.test'))).state).toBe('sent');
	expect((await send(await write('y@any.test'))).state).toBe('waiting');

	// Drafts level: drafts yes, sending no.
	await jean.level(box, SendLevel.DRAFTS);
	await expect(send(await write('anna@friends.test'))).rejects.toThrow('allows drafts only');
});
