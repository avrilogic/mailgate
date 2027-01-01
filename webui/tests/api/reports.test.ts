import { Code } from '@connectrpc/connect';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { afterAll, beforeAll, beforeEach, expect, it } from 'vitest';
import { ReportKind, ReportTarget } from '../../src/lib/gen/mailgate/v1/report_pb.js';
import { newPerson, refused } from './client.js';
import { Agent, World, type Result } from './world.js';

interface Call {
	path: string;
	authorization?: string;
	body: Result;
}

/** A postgate: the operator's inbox and the outpost of the author in one. */
class Postgate {
	/** What came, apart from questions for news. */
	readonly calls: Call[] = [];
	/** What it answers next time instead, as `[status, body]`. */
	answer?: [number, Result];
	updates: Result[] = [];
	states: Result[] = [];
	private number = 41;
	private readonly server: Server;

	constructor() {
		this.server = createServer(async (req, res) => {
			let text = '';
			for await (const part of req) text += part;
			const body = JSON.parse(text) as Result;
			const call = req.url!.split('.').at(-1)!;
			const [status, answer] = this.say(call, body);
			if (call.endsWith('/SubmitReport')) this.calls.push({ path: req.url!, authorization: req.headers.authorization, body });
			res.writeHead(status, { 'Content-Type': 'application/json' }).end(JSON.stringify(answer));
		});
	}

	private say(call: string, body: Result): [number, Result] {
		if (call === 'ReportService/PullUpdates') {
			const updates = this.updates.filter((u) => Number(u.seq) > Number(body.after));
			return [200, { updates, cursor: updates.at(-1)?.seq ?? body.after }];
		}
		if (call === 'OutpostService/GetReports') return [200, { reports: this.states.filter((s) => body.ticketIds.includes(s.ticketId)) }];
		const answer = this.answer;
		this.answer = undefined;
		return answer ?? [200, { ticketId: `t${++this.number}`, number: this.number }];
	}

	async start(): Promise<string> {
		await new Promise<void>((done) => this.server.listen(0, '127.0.0.1', done));
		return `http://127.0.0.1:${(this.server.address() as AddressInfo).port}`;
	}
	stop() {
		this.server.closeAllConnections();
		return new Promise((done) => this.server.close(done));
	}
}

const postgate = new Postgate();
let world: World;
/** The program reads where the author's outpost is. If not, it would write to the real one. */
let redirected = false;
beforeAll(async () => {
	const url = await postgate.start();
	world = await World.start({
		MAILGATE_POSTGATE_URL: url + '/', // a slash too much does no harm
		MAILGATE_POSTGATE_KEY: 'pgk_test',
		MAILGATE_UPSTREAM_REPORTS: 'true',
		MAILGATE_UPSTREAM_URL: url,
		MAILGATE_UPSTREAM_APP_KEY: 'pga_test',
		MAILGATE_UPSTREAM_INFO: 'version, contact'
	});
	redirected = (await world.admin.admin.getPlatform({})).upstreamInfo.includes('contact');
}, 60_000);
beforeEach(() => void (postgate.calls.length = 0));
afterAll(async () => {
	await world?.stop();
	await postgate.stop();
});

const bug = { kind: ReportKind.BUG, title: ' It  fails ', text: ' When I click. ' };
const { OPERATOR, AUTHOR } = ReportTarget;

it('passes on what a person writes, and brings the answer back', async () => {
	const jean = await world.person();
	jean.headers = { 'User-Agent': 'Test browser' };
	expect(await jean.reports.getReportOptions({})).toMatchObject({ enabled: true, targets: [OPERATOR], authorInfo: [] });
	expect((await jean.reports.submitReport({ ...bug, page: '/drafts', contact: 'Jean' })).number).toBe(42);
	expect(postgate.calls).toEqual([
		{
			path: '/postgate.v1.ReportService/SubmitReport',
			authorization: 'Bearer pgk_test',
			body: {
				requestId: expect.any(String),
				kind: 'KIND_BUG',
				source: 'SOURCE_PERSON',
				title: 'It fails',
				text: 'When I click.',
				reporter: { ref: jean.id, name: 'Jean' },
				client: 'mailgate/web',
				appVersion: expect.any(String),
				page: '/drafts',
				browser: 'Test browser'
			}
		}
	]);
	const mine = async () => (await jean.reports.listMyReports({})).reports;
	expect(await mine()).toMatchObject([{ target: OPERATOR, number: 42, title: 'It fails', status: 'new', issueUrl: '', replies: [] }]);
	expect((await (await world.person()).reports.listMyReports({})).reports).toEqual([]);

	// The service asks when it starts, and then every minute.
	const news = { ticketId: 't42', text: 'Fixed.', author: 'Jane', createdAt: '2026-12-20T10:00:00.5Z' };
	postgate.updates.push(
		{ seq: '5', kind: 'UPDATE_KIND_STATUS', ticketId: 't42', status: 'STATUS_OPEN', issueUrl: 'https://git.example.test/1' },
		{ seq: '6', kind: 'UPDATE_KIND_REPLY', ...news },
		{ seq: '7', kind: 'UPDATE_KIND_REPLY', ...news }, // told twice
		{ seq: '8', kind: 'UPDATE_KIND_REPLY', ...news, ticketId: 'nobody' }
	);
	await world.restart();
	await world.until('the answer is there', async () => (await mine())[0]!.replies.length > 0);
	expect(await mine()).toMatchObject([
		{ status: 'open', issueUrl: 'https://git.example.test/1', replies: [{ text: 'Fixed.', author: 'Jane', at: { seconds: 1797760800n, nanos: 5e8 } }] }
	]);
	// It goes on where it was.
	postgate.updates.splice(0, 4, { seq: '9', kind: 'UPDATE_KIND_DELETED', ticketId: 't42' });
	await world.restart();
	await world.until('it is deleted', async () => (await mine())[0]!.status === 'deleted');
	expect(await mine()).toMatchObject([{ issueUrl: 'https://git.example.test/1', replies: [{ text: 'Fixed.' }] }]);
});

it('takes reports of agents, without what is private', async () => {
	const jean = await world.person();
	const agent = await jean.agent();
	const draft = crypto.randomUUID();
	const report = {
		kind: 'bug',
		title: 'get_message fails for anna@friends.test',
		text: `Draft ${draft} from Anna <anna@friends.test>, token ABCDEFGHIJKLMNOPQRSTUVWXYZ, key pgk_${'a1'.repeat(20)}.`,
		tool: 'get_message',
		request_id: '1'
	};
	const { number, message } = await agent.tool('report_issue', report);
	expect(message).toBe(`Reported as #${number}. The user finds it, and any answer, under My reports in mailgate.`);
	const sent = {
		path: '/postgate.v1.ReportService/SubmitReport',
		authorization: 'Bearer pgk_test',
		body: {
			requestId: expect.stringMatching(/^[0-9a-f]{64}$/),
			kind: 'KIND_BUG',
			source: 'SOURCE_AGENT',
			title: 'get_message fails for [address removed]',
			text: `Draft ${draft} from Anna <[address removed]>, token [removed], key [removed].`,
			reporter: { ref: jean.id },
			client: 'mailgate/mcp',
			appVersion: expect.any(String),
			context: [{ name: 'tool', value: 'get_message' }]
		}
	};
	expect(postgate.calls).toEqual([sent]);

	// The same id is the same request, but not for somebody else.
	await agent.tool('report_issue', report);
	await (await (await world.person()).agent()).tool('report_issue', { ...report, kind: 'note' });
	const [first, again, other] = postgate.calls.map((c) => c.body);
	expect(again!.requestId).toBe(first!.requestId);
	expect(other!.requestId).not.toBe(first!.requestId);
	expect(other!.kind).toBe('KIND_NOTE');

	expect((await jean.reports.listMyReports({})).reports[0]).toMatchObject({ target: OPERATOR, title: sent.body.title });
	expect((await jean.audit.listAudit({})).entries[0]).toMatchObject({ action: 'report_issue', object: 'get_message' });
	for (const [wrong, text] of [
		[{ kind: 'question' }, 'kind must be bug, idea or note'],
		[{ title: ' ' }, 'the title must have 1 to 200 characters'],
		[{ text: '' }, 'the text must have 1 to 20000 characters'],
		[{ tool: 'a b '.repeat(50) }, 'tool may have at most 100 characters'],
		[{ request_id: 'x'.repeat(65) }, 'request_id may have at most 64 characters']
	] as const)
		await expect(agent.tool('report_issue', { ...report, ...wrong })).rejects.toThrow(text);

	// An agent that loops leaves the person their own ten.
	for (let i = 0; i < 8; i++) await agent.tool('report_issue', { ...report, request_id: '' });
	await expect(agent.tool('report_issue', report)).rejects.toThrow('at most 10 reports an hour; try again later');
	await jean.reports.submitReport(bug);
});

it('checks what a person writes, and how often', async () => {
	const jean = await world.person();
	for (const [wrong, text] of [
		[{ kind: ReportKind.UNSPECIFIED }, 'choose bug, idea or question'],
		[{ title: '' }, 'the title must have 1 to 200 characters'],
		[{ title: 'ä'.repeat(201) }, 'the title must have 1 to 200 characters'],
		[{ text: 'x'.repeat(20_001) }, 'the text must have 1 to 20000 characters'],
		[{ contact: 'x'.repeat(201) }, 'the contact may have at most 200 characters']
	] as const)
		expect(await refused(jean.reports.submitReport({ ...bug, ...wrong }), Code.InvalidArgument)).toBe(text);
	expect(postgate.calls).toEqual([]);

	// What postgate refuses comes back in words.
	postgate.answer = [400, { code: 'invalid_argument', message: 'no such thing' }];
	expect(await refused(jean.reports.submitReport(bug), Code.InvalidArgument)).toBe('no such thing');
	postgate.answer = [429, { code: 'resource_exhausted', message: 'x' }];
	expect(await refused(jean.reports.submitReport(bug), Code.ResourceExhausted)).toBe('the report inbox takes no more reports today');
	postgate.answer = [401, { code: 'unauthenticated', message: 'the key is wrong' }];
	expect(await refused(jean.reports.submitReport(bug), Code.Internal)).not.toContain('key');

	for (let i = 0; i < 7; i++) await jean.reports.submitReport(bug);
	expect(await refused(jean.reports.submitReport(bug), Code.ResourceExhausted)).toBe('at most 10 reports an hour; try again later');
});

const upstream = { ...bug, target: AUTHOR, page: '/drafts', contact: 'Jean' };

it('lets admins write to the author, and nobody else', async () => {
	const jean = await world.person();
	expect(await refused(jean.reports.submitReport(upstream), Code.PermissionDenied)).toBe(
		'reports to the author of mailgate are not allowed for you on this installation'
	);
	// The operator gave no contact, so there is none to send.
	const options = await world.admin.reports.getReportOptions({});
	expect(options).toMatchObject({ enabled: true, targets: [OPERATOR, AUTHOR], authorInfo: ['version'] });
});

it('tells the author nothing about the person', async ({ skip }) => {
	skip(!redirected, 'the program does not read MAILGATE_UPSTREAM_*');
	const jean = await world.person();
	const { admin } = world;
	const { number } = await admin.reports.submitReport(upstream);
	const body = {
		app: 'mailgate',
		appKey: 'pga_test',
		installationId: expect.stringMatching(/^mg-[0-9a-f]{32}$/),
		requestId: expect.any(String),
		kind: 'KIND_BUG',
		title: 'It fails',
		text: 'When I click.',
		appVersion: expect.any(String),
		page: '/drafts',
		info: { version: expect.any(String) }
	};
	expect(postgate.calls).toEqual([{ path: '/postgate.v1.OutpostService/SubmitReport', authorization: undefined, body }]);

	// Everybody may, if the operator says so; the installation stays the same one.
	postgate.states = [{ ticketId: `t${number}`, status: 'STATUS_DONE', issueUrl: '', replies: [{ text: 'Thanks.', at: '2026-12-20T10:00:00Z' }] }];
	await world.restart({ MAILGATE_UPSTREAM_REPORTERS: 'users', MAILGATE_UPSTREAM_CONTACT: 'ops@example.test' });
	await jean.reports.submitReport(upstream);
	expect(postgate.calls[1]!.body).toMatchObject({ installationId: postgate.calls[0]!.body.installationId, info: { contact: 'ops@example.test' } });
	const mine = async () => (await admin.reports.listMyReports({})).reports;
	await world.until('the author answered', async () => (await mine())[0]!.status === 'done');
	expect(await mine()).toMatchObject([{ target: AUTHOR, number, replies: [{ text: 'Thanks.', author: 'author' }] }]);
});

it('offers nothing where no postgate is set up', async () => {
	const { browser } = await newPerson();
	expect(await browser.reports.getReportOptions({})).toMatchObject({ enabled: false, targets: [], authorInfo: [] });
	expect(await refused(browser.reports.submitReport(bug), Code.FailedPrecondition)).toBe('reports are not set up on this server');
	const agent = new Agent(browser);
	await agent.connect();
	expect(Object.keys(await agent.descriptions())).not.toContain('report_issue');
	expect(agent.client.getInstructions()).not.toContain('report_issue');
});

// The last one: nobody answers after it.
it('says so if postgate is not there', async () => {
	const jean = await world.person();
	await postgate.stop();
	const text = 'inbox cannot be reached; try again later';
	expect(await refused(jean.reports.submitReport(bug), Code.FailedPrecondition)).toBe(`the report ${text}`);
	if (redirected)
		expect(await refused(jean.reports.submitReport(upstream), Code.FailedPrecondition)).toBe(`the author's report ${text}`);
});
