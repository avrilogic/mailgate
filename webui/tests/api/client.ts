import { Code, ConnectError, createClient } from '@connectrpc/connect';
import { createConnectTransport } from '@connectrpc/connect-web';
import { expect, inject } from 'vitest';
import { AccountService } from '../../src/lib/gen/mailgate/v1/account_pb.js';
import { ConnectionService } from '../../src/lib/gen/mailgate/v1/connection_pb.js';
import { LiveService } from '../../src/lib/gen/mailgate/v1/live_pb.js';
import { MailboxService } from '../../src/lib/gen/mailgate/v1/mailbox_pb.js';

/** A browser of its own: the two services sharing one cookie jar. */
export class Browser {
	cookie = '';
	/** The Set-Cookie header of the last answer that had one. */
	setCookie = '';
	/** Headers a browser would add. */
	headers: Record<string, string> = {};

	private transport = createConnectTransport({
		baseUrl: inject('url'),
		fetch: async (input, init) => {
			const headers = new Headers(init?.headers);
			if (this.cookie) headers.set('Cookie', this.cookie);
			for (const [k, v] of Object.entries(this.headers)) headers.set(k, v);
			const res = await fetch(input, { ...init, headers });
			const set = res.headers.get('set-cookie');
			if (set) {
				this.setCookie = set;
				this.cookie = set.split(';')[0]!;
			}
			return res;
		}
	});
	accounts = createClient(AccountService, this.transport);
	mailboxes = createClient(MailboxService, this.transport);
	connections = createClient(ConnectionService, this.transport);
	live = createClient(LiveService, this.transport);

	/** Opens the live stream; resolves when the server ends it. */
	async watch(): Promise<void> {
		for await (const _ of this.live.watch({})) {
			// changes do not matter here
		}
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
