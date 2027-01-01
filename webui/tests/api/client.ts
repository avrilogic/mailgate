import { Code, ConnectError, createClient } from '@connectrpc/connect';
import { createConnectTransport } from '@connectrpc/connect-web';
import { expect, inject } from 'vitest';
import { AccountService } from '../../src/lib/gen/mailgate/v1/account_pb.js';
import { AdminService } from '../../src/lib/gen/mailgate/v1/admin_pb.js';
import { AuditService } from '../../src/lib/gen/mailgate/v1/audit_pb.js';
import { ConnectionService } from '../../src/lib/gen/mailgate/v1/connection_pb.js';
import { DraftService } from '../../src/lib/gen/mailgate/v1/draft_pb.js';
import { LiveService, type WatchResponse } from '../../src/lib/gen/mailgate/v1/live_pb.js';
import { MailboxService } from '../../src/lib/gen/mailgate/v1/mailbox_pb.js';
import { PageService } from '../../src/lib/gen/mailgate/v1/page_pb.js';
import { PushService } from '../../src/lib/gen/mailgate/v1/push_pb.js';
import { ReportService } from '../../src/lib/gen/mailgate/v1/report_pb.js';

/** A browser of its own: the services sharing one cookie jar. */
export class Browser {
	cookie = '';
	/** The Set-Cookie header of the last answer that had one. */
	setCookie = '';
	/** Headers a browser would add. */
	headers: Record<string, string> = {};

	readonly url;
	readonly accounts;
	readonly mailboxes;
	readonly drafts;
	readonly connections;
	readonly audit;
	readonly live;
	readonly push;
	readonly reports;
	readonly pages;
	readonly admin;

	constructor(url: string = inject('url'), useBinaryFormat = false) {
		this.url = url;
		const transport = createConnectTransport({ baseUrl: url, useBinaryFormat, fetch: (input, init) => this.fetch(input, init) });
		this.accounts = createClient(AccountService, transport);
		this.mailboxes = createClient(MailboxService, transport);
		this.drafts = createClient(DraftService, transport);
		this.connections = createClient(ConnectionService, transport);
		this.audit = createClient(AuditService, transport);
		this.live = createClient(LiveService, transport);
		this.push = createClient(PushService, transport);
		this.reports = createClient(ReportService, transport);
		this.pages = createClient(PageService, transport);
		this.admin = createClient(AdminService, transport);
	}

	/** Fetches with the cookies; a redirect is an answer, not followed. */
	async fetch(input: RequestInfo | URL, init?: RequestInit): Promise<Response> {
		const headers = new Headers(init?.headers);
		if (this.cookie) headers.set('Cookie', this.cookie);
		for (const [k, v] of Object.entries(this.headers)) headers.set(k, v);
		const res = await fetch(input, { redirect: 'manual', ...init, headers });
		const set = res.headers.get('set-cookie');
		if (set) {
			this.setCookie = set;
			this.cookie = set.split(';')[0]!;
		}
		return res;
	}

	/** Opens the live stream; resolves when the server ends it. */
	async watch(seen: (change: WatchResponse) => void = () => {}, signal?: AbortSignal): Promise<void> {
		for await (const change of this.live.watch({}, { signal })) seen(change);
	}
}

export async function signedIn(who = inject('admin')): Promise<Browser> {
	const b = new Browser();
	await b.accounts.signIn(who);
	return b;
}

/** A browser signed in with a new, ordinary account. */
export async function newPerson() {
	const admin = await signedIn();
	const email = `p-${crypto.randomUUID()}@example.test`;
	const { password } = await admin.accounts.createAccount({ email, name: 'Person' });
	return { admin, browser: await signedIn({ email, password }), email, password };
}

/** Expects a call to fail with this code and returns the message. */
export async function refused(call: Promise<unknown>, code: Code): Promise<string> {
	const err = await call.then(
		() => undefined,
		(e) => ConnectError.from(e)
	);
	expect(err && Code[err.code], err?.message ?? 'the call went through').toBe(Code[code]);
	return err!.rawMessage;
}

/** Posts a form, as OAuth wants it, and returns the JSON of the answer. */
export async function form(url: string, fields: Record<string, string>, headers: Record<string, string> = {}) {
	const res = await fetch(url, { method: 'POST', headers, body: new URLSearchParams(fields) });
	const text = await res.text();
	return { status: res.status, headers: res.headers, answer: (text ? JSON.parse(text) : {}) as Record<string, string> };
}
