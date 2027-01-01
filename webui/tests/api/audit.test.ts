import { Code } from '@connectrpc/connect';
import { afterAll, beforeAll, expect, it } from 'vitest';
import { AuditOutcome, type AuditEntry } from '../../src/lib/gen/mailgate/v1/audit_pb.js';
import { SendLevel } from '../../src/lib/gen/mailgate/v1/mailbox_pb.js';
import { refused } from './client.js';
import { asSeen, bankMail, World } from './world.js';

let world: World;
beforeAll(async () => void (world = await World.start()), 60_000);
afterAll(() => world?.stop());

it('keeps what the agent and the person did, newest first', async () => {
	const jean = await world.person();
	const work = await jean.mailbox('Work');
	const other = await jean.mailbox('Private');
	await jean.level(work, SendLevel.ALLOWLIST, { allowlist: ['tom@work.test'] });
	const agent = await jean.agent(work);
	const [connection] = (await jean.connections.listConnections({})).connections;
	const uid = world.mail.add('INBOX', bankMail);
	const inbox = { mailbox_id: work, folder: 'INBOX' };

	await agent.tool('list_mailboxes');
	await agent.tool('list_folders', { mailbox_id: work });
	await agent.tool('search_messages', { ...inbox, subject: 'statement' });
	await agent.tool('get_message', { ...inbox, uid });
	await expect(agent.tool('list_folders', { mailbox_id: other })).rejects.toThrow('there is no such mailbox');
	const toTom = await agent.tool('create_draft', { mailbox_id: work, to: ['tom@work.test'], subject: 'Secret', text: 'Secret' });
	await agent.tool('send_draft', asSeen(toTom));
	const toBoss = await agent.tool('create_draft', { mailbox_id: work, to: ['boss@corp.test'], text: 'I quit' });
	const waiting = await agent.tool('send_draft', asSeen(toBoss));
	await jean.drafts.rejectDraft({ id: toBoss.id, version: BigInt(waiting.version), note: 'Not today.' });
	await agent.tool('delete_draft', asSeen(await agent.tool('get_draft', { draft_id: toBoss.id })));

	const names: Record<string, string> = { '': '-', [work]: 'work', [other]: 'private', [connection!.id]: 'agent', [toTom.id]: 'tom', [toBoss.id]: 'boss' };
	const line = (e: AuditEntry) =>
		[names[e.connectionId] ?? '?', e.action, names[e.mailboxId] ?? '?', names[e.object] ?? e.object, AuditOutcome[e.outcome], e.detail].join(' | ');
	const { entries, nextPageToken } = await jean.audit.listAudit({});
	expect(entries.map(line)).toEqual([
		'agent | delete_draft | work | boss | OK | ',
		'- | reject | work | boss | OK | ',
		'agent | send_draft | work | boss | OK | ',
		'agent | create_draft | work | boss | OK | ',
		'agent | send_draft | work | tom | OK | ',
		'agent | create_draft | work | tom | OK | ',
		'agent | list_folders | private | - | REFUSED | there is no such mailbox',
		`agent | get_message | work | INBOX/${uid} | OK | `,
		'agent | search_messages | work | INBOX | OK | ',
		'agent | list_folders | work | - | OK | ',
		'agent | list_mailboxes | - | - | OK | ',
		'- | mailbox.update | work | - | OK | ',
		'- | mailbox.create | private | - | OK | ',
		'- | mailbox.create | work | - | OK | '
	]);
	expect(nextPageToken).toBe('');

	// The same list in pages and through the filters.
	const ids = entries.map((e) => e.id);
	const paged: string[] = [];
	let pageToken = '';
	do {
		const page = await jean.audit.listAudit({ pageSize: 5, pageToken });
		expect(page.entries.length).toBeLessThanOrEqual(5);
		paged.push(...page.entries.map((e) => e.id));
		pageToken = page.nextPageToken;
	} while (pageToken);
	expect(paged).toEqual(ids);
	const filtered = async (filter: { connectionId?: string; mailboxId?: string }) => (await jean.audit.listAudit(filter)).entries.map((e) => e.id);
	expect(await filtered({ connectionId: connection!.id })).toEqual(entries.filter((e) => e.connectionId).map((e) => e.id));
	expect(await filtered({ mailboxId: other })).toEqual(entries.filter((e) => e.mailboxId === other).map((e) => e.id));

	for (const pageSize of [-1, 201])
		expect(await refused(jean.audit.listAudit({ pageSize }), Code.InvalidArgument)).toBe('page size must be 1 to 200');
	expect(await refused(jean.audit.listAudit({ pageToken: 'x' }), Code.InvalidArgument)).toContain('start with the first page');
	expect((await (await world.person()).audit.listAudit({})).entries).toEqual([]);

	// Nothing of a mail is kept, and nothing at all after a year.
	expect(JSON.stringify(await world.sql`SELECT * FROM audit_entries`)).not.toContain('Secret');
	await world.sql`UPDATE audit_entries SET at = now() - interval '366 days' WHERE id = ${ids.at(-1)!}`;
	await world.restart();
	await world.until('the old entry is gone', async () => (await world.rows('audit_entries')) === ids.length - 1);
});
