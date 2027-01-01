// What the operator sets up: the view for admins, limits, pages, push, and the
// commands.
import { Code } from '@connectrpc/connect';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterAll, beforeAll, describe, expect, inject, it } from 'vitest';
import { Browser, newPerson, refused, signedIn } from './client.js';
import { command, freePort } from './service.js';
import { World } from './world.js';

const folder = mkdtempSync(join(tmpdir(), 'mailgate-platform-'));
const page = (name: string, text: string) => writeFileSync(join(folder, name), text);
// The private key, then the public one; a line each.
const keys = command(['vapid-keys']);
const [, publicKey] = keys.trim().split('\n');

let world: World;
beforeAll(async () => {
	page('20-privacy.md', '# Privacy\n\nWe keep *little*.\n\n| a |\n| - |\n| 1 |\n');
	page('10-imprint.md', '# Imprint\n\nJane Doe<script>alert(1)</script>\n');
	page('terms.md', 'No title, see https://example.test/terms\n');
	page('notes.txt', 'ignored');
	page('Bad Name.md', '# ignored');
	world = await World.start({
		MAILGATE_PAGES_DIR: folder,
		MAILGATE_VAPID_KEYS: keys.trim().replace('\n', ','),
		MAILGATE_MAX_ATTACHMENT_MB: '12',
		MAILGATE_COOKIE_SECURE: '' // the default
	});
}, 60_000);
afterAll(async () => {
	await world?.stop();
	rmSync(folder, { recursive: true, force: true });
});

it('marks the cookie as secure, unless told otherwise', () => {
	expect(world.admin.setCookie.split('; ')).toContain('Secure');
});

describe('the platform', () => {
	it('is shown to admins only', async () => {
		const { mail } = world;
		expect(await world.admin.admin.getPlatform({})).toMatchObject({
			publicUrl: world.url,
			version: expect.any(String),
			openSignUp: false,
			googleSignIn: false,
			push: true,
			postgateUrl: '',
			upstreamReports: false,
			upstreamReporters: 'admins',
			upstreamInfo: ['version'],
			mailPorts: [mail.imapPort, mail.smtpPort, mail.stuckPort],
			mailPrivateNetworks: true,
			pages: ['terms', 'Imprint', 'Privacy'],
			accounts: expect.any(Number),
			settingsVersion: 0n,
			settings: { shareLinks: false },
			defaultSettings: { maxAttachmentMb: 12, shareLinks: false, maxLinkGb: 2, keepDays: 30, keepAfterDays: 7, spaceGb: 20 },
			canShareLinks: false,
			usedSpace: 0n
		});
		const person = await world.person();
		expect(await refused(person.admin.getPlatform({}), Code.PermissionDenied)).toBe('only an admin can do this');
		expect(await refused(person.admin.updateSettings({ settings: {} }), Code.PermissionDenied)).toBe('only an admin can do this');
		await refused(new Browser(world.url).admin.getPlatform({}), Code.Unauthenticated);
	});

	it('takes limits that make sense, from who saw the last ones', async () => {
		const { admin } = world.admin;
		const first = await admin.updateSettings({ version: 0n, settings: { maxAttachmentMb: 40, keepDays: 14 } });
		expect(first).toMatchObject({ version: 1n, settings: { maxAttachmentMb: 40, keepDays: 14, shareLinks: false } });
		expect(first.settings!.maxLinkGb).toBeUndefined();
		await refused(admin.updateSettings({ version: 0n, settings: {} }), Code.Aborted);

		for (const [settings, message] of [
			[{ maxAttachmentMb: 101 }, 'the largest attachment must be 1 to 100 MB'],
			[{ maxAttachmentMb: -1 }, 'the largest attachment must be 1 to 100 MB'],
			[{ maxAttachmentMb: 0 }, '0 is no value here; leave the field empty for the default'],
			[{ maxLinkGb: 101, spaceGb: 200 }, 'the largest file behind a link must be 1 to 100 GB'],
			[{ keepDays: 366 }, 'the time a file is kept must be 1 to 365 days'],
			[{ keepAfterDays: -1 }, 'the time a file is kept after its download must be 1 to 365 days'],
			[{ spaceGb: 10_001 }, 'the space for files behind links must be 1 to 10000 GB'],
			[{ maxLinkGb: 21 }, 'a file of 21 GB does not fit into 20 GB for all files'],
			[{ spaceGb: 1 }, 'a file of 2 GB does not fit into 1 GB for all files']
		] as const)
			expect(await refused(admin.updateSettings({ version: 1n, settings }), Code.InvalidArgument)).toBe(message);
		const links = admin.updateSettings({ version: 1n, settings: { shareLinks: true } });
		expect(await refused(links, Code.FailedPrecondition)).toBe('the server has no folder for files; set MAILGATE_FILES_DIR first');

		// Empty is the default again.
		expect((await admin.updateSettings({ version: 1n, settings: {} })).version).toBe(2n);
		expect((await admin.getPlatform({})).settings!.maxAttachmentMb).toBeUndefined();
	});
});

it('renders the pages of the operator for everybody', async () => {
	const { pages } = new Browser(world.url);
	expect((await pages.listPages({})).pages.map((p) => [p.slug, p.title])).toEqual([
		['terms', 'terms'],
		['imprint', 'Imprint'],
		['privacy', 'Privacy']
	]);
	const imprint = await pages.getPage({ slug: 'imprint' });
	expect(imprint.title).toBe('Imprint');
	expect(imprint.html).toContain('<h1>Imprint</h1>');
	expect(imprint.html).not.toContain('<script');
	const { html } = await pages.getPage({ slug: 'privacy' });
	expect(html).toContain('<em>little</em>');
	expect(html).toMatch(/<table>[^]*<td>1<\/td>/);
	expect((await pages.getPage({ slug: 'terms' })).html).toContain('<a href="https://example.test/terms">');
	for (const slug of ['nope', 'notes', '../imprint'])
		expect(await refused(pages.getPage({ slug }), Code.NotFound)).toBe(`there is no page "${slug}"`);

	// An edit shows without a restart.
	page('10-imprint.md', '# Legal notice\n');
	expect((await pages.listPages({})).pages[1]!.title).toBe('Legal notice');
});

// That a waiting draft is told to a device cannot be seen from here: endpoints
// are at the push services of the browsers only.
describe('push', () => {
	const device = (n: number | string) => ({ endpoint: `https://fcm.googleapis.com/fcm/send/${n}`, p256dh: 'key', auth: 'auth' });

	it('takes the devices of a person, 20 at most', async () => {
		const jean = await world.person();
		const devices = async () =>
			(await world.sql`SELECT endpoint FROM push_subscriptions WHERE account_id = ${jean.id} ORDER BY created_at`).map((r) => r.endpoint.split('/').at(-1));
		expect((await jean.push.getPushKey({})).key).toBe(publicKey);
		expect(Buffer.from(publicKey!, 'base64url')).toHaveLength(65);
		expect((await jean.push.sendTestPush({})).devices).toBe(0);

		for (let i = 1; i <= 21; i++) await jean.push.subscribe(device(i));
		await jean.push.subscribe(device(21)); // the same device again
		expect(await devices()).toEqual(Array.from({ length: 20 }, (_, i) => String(i + 2)));
		for (let i = 3; i <= 21; i++) await jean.push.unsubscribe(device(i));
		expect(await devices()).toEqual(['2']);

		// Nobody ends the subscription of somebody else, but a browser can change hands.
		const other = await world.person();
		await other.push.unsubscribe(device(2));
		expect(await devices()).toEqual(['2']);
		await other.push.subscribe(device(2));
		expect(await devices()).toEqual([]);
	});

	it('speaks to the push services of browsers only', async () => {
		const jean = await world.person();
		for (const endpoint of ['https://web.push.apple.com/x', 'https://wns2-x.notify.windows.com/w/?token=x', 'https://updates.push.services.mozilla.com/wpush/v2/x'])
			await jean.push.subscribe({ ...device(0), endpoint });
		for (const endpoint of ['http://fcm.googleapis.com/x', 'https://evil.test/x', 'https://127.0.0.1/x', 'https://fcm.googleapis.com.evil.test/x', ''])
			expect(await refused(jean.push.subscribe({ ...device(0), endpoint }), Code.InvalidArgument)).toBe("this browser's push service is not supported");
		expect(await refused(jean.push.subscribe({ ...device(0), auth: '' }), Code.InvalidArgument)).toBe('the subscription keys are missing');
	});

	it('says so where it is not set up', async () => {
		const { browser } = await newPerson();
		expect((await browser.push.getPushKey({})).key).toBe('');
		expect(await refused(browser.push.subscribe(device(1)), Code.FailedPrecondition)).toBe('push is not set up on this server');
	});
});

describe('a command', () => {
	const fails = (words: string[], more: Record<string, string> = {}) => {
		try {
			return `it went through: ${command(words, more)}`;
		} catch (err) {
			const { status, stderr } = err as { status: number; stderr: string };
			return `${status} ${stderr.trim()}`;
		}
	};

	it('says how to use it', () => {
		for (const words of [[], ['nope']]) expect(fails(words)).toMatch(/^1 mailgate: usage:\n {2}mailgate serve\n/);
	});

	it('makes an admin once', async () => {
		const { email } = inject('admin');
		const again = fails(['create-admin', '--email', email.toUpperCase(), '--name', 'Twin']);
		expect(again).toMatch(/^1 mailgate: .*already/);
		expect(fails(['create-admin', '--email', 'x', '--name', 'X'])).toMatch(/^1 mailgate: .*e-mail/);
		expect((await (await signedIn()).accounts.getMe({})).account!.isAdmin).toBe(true);
	});

	it('migrates, and does nothing the second time', () => {
		expect(command(['migrate'])).toBe('the database is up to date\n');
	});

	it('asks the service how it is', async () => {
		expect(command(['healthcheck'], { MAILGATE_ADDR: new URL(inject('url')).host })).toBe('');
		expect(fails(['healthcheck'], { MAILGATE_ADDR: `127.0.0.1:${await freePort()}` })).toMatch(/^1 mailgate: /);
	});

	it('does not serve with settings that make no sense', () => {
		for (const [name, value, names] of [
			['MAILGATE_COOKIE_SECURE', 'maybe'],
			['MAILGATE_SECRET_KEY', 'short', 'the secret key must be base64'],
			['MAILGATE_PUBLIC_URL', 'mail.example.test'],
			['MAILGATE_MAX_ATTACHMENT_MB', '101'],
			['MAILGATE_MAIL_PORTS', 'x'],
			['MAILGATE_VAPID_KEYS', 'x', 'mailgate vapid-keys'],
			['MAILGATE_POSTGATE_URL', 'http://127.0.0.1:9'],
			['MAILGATE_GOOGLE_CLIENT_ID', 'x'],
			['MAILGATE_UPSTREAM_REPORTS', 'maybe'],
			['MAILGATE_DATABASE_URL', '']
		] as const) {
			const said = fails(['serve'], { MAILGATE_ADDR: '127.0.0.1:0', [name]: value });
			expect(said, name).toMatch(/^1 [^]*mailgate: /);
			expect(said, name).toContain(names ?? name);
		}
	});
});
