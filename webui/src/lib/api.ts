// The only place that makes clients. Pages import them from here.
import { Code, ConnectError, createClient, type Interceptor } from '@connectrpc/connect';
import { createConnectTransport } from '@connectrpc/connect-web';
import { goto } from '$app/navigation';
import { AccountService } from './gen/mailgate/v1/account_pb.js';
import { AdminService } from './gen/mailgate/v1/admin_pb.js';
import { AuditService } from './gen/mailgate/v1/audit_pb.js';
import { ReportService } from './gen/mailgate/v1/report_pb.js';
import { LiveService } from './gen/mailgate/v1/live_pb.js';
import { PageService } from './gen/mailgate/v1/page_pb.js';
import { PushService } from './gen/mailgate/v1/push_pb.js';
import { DraftService } from './gen/mailgate/v1/draft_pb.js';
import { ConnectionService } from './gen/mailgate/v1/connection_pb.js';
import { MailboxService } from './gen/mailgate/v1/mailbox_pb.js';

// An expired session sends the browser to the login page and back.
const signInAgain: Interceptor = (next) => async (req) => {
	try {
		return await next(req);
	} catch (err) {
		const signingIn = req.method === AccountService.method.signIn;
		if (ConnectError.from(err).code === Code.Unauthenticated && !signingIn && location.pathname !== '/login') {
			await goto('/login?next=' + encodeURIComponent(location.pathname + location.search));
		}
		throw err;
	}
};

const transport = createConnectTransport({
	baseUrl: typeof location === 'undefined' ? 'http://localhost' : location.origin,
	interceptors: [signInAgain]
});

export const accounts = createClient(AccountService, transport);
export const admin = createClient(AdminService, transport);
export const mailboxes = createClient(MailboxService, transport);
export const reports = createClient(ReportService, transport);
export const live = createClient(LiveService, transport);
export const pages = createClient(PageService, transport);
export const push = createClient(PushService, transport);
export const drafts = createClient(DraftService, transport);
export const connections = createClient(ConnectionService, transport);
export const audit = createClient(AuditService, transport);

/** The message of a failed call, for a toast or an alert. */
export function errorText(err: unknown): string {
	const e = ConnectError.from(err);
	// The browser's own words for "no connection" help nobody.
	if (e.cause instanceof TypeError) return 'The server cannot be reached.';
	return e.rawMessage || 'Something went wrong.';
}

/** Whether somebody else changed the thing in the meantime. */
export function isStale(err: unknown): boolean {
	return ConnectError.from(err).code === Code.Aborted;
}
