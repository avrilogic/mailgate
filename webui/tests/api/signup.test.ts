import { Code } from '@connectrpc/connect';
import { afterAll, beforeAll, expect, it } from 'vitest';
import { Browser, refused } from './client.js';
import { World } from './world.js';

// Google itself is not asked here: nothing in these tests goes that far.
let world: World;
beforeAll(async () => {
	world = await World.start({ MAILGATE_GOOGLE_CLIENT_ID: 'test', MAILGATE_GOOGLE_CLIENT_SECRET: 'test' });
}, 60_000);
afterAll(() => world?.stop());

const password = 'a long password';

it('takes an invitation, once', async () => {
	const { admin } = world;
	const email = 'new@example.test';
	const { link, invitation } = await admin.accounts.createInvitation({ email });
	expect([invitation!.email, invitation!.usedAt]).toEqual([email, undefined]);
	const days = Number(invitation!.expiresAt!.seconds - invitation!.createdAt!.seconds) / 86_400;
	expect(days).toBe(14);
	const to = new URL(link, world.url);
	const token = to.searchParams.get('invitation')!;
	expect(link).toBe(`/signup?invitation=${token}`);

	const stranger = new Browser(world.url);
	expect(await stranger.accounts.getSignInOptions({})).toMatchObject({ google: true, openSignUp: false });
	const signUp = (b: Browser, invitation: string, email: string) => b.accounts.signUp({ invitation, email, name: 'New', password });
	expect(await refused(signUp(stranger, '', 'x@example.test'), Code.PermissionDenied)).toContain('needs an invitation');
	expect(await refused(signUp(stranger, 'made-up', email), Code.NotFound)).toContain('ask for a new one');
	expect((await stranger.accounts.checkInvitation({ token })).email).toBe(email);
	expect(await refused(signUp(stranger, token, 'other@example.test'), Code.PermissionDenied)).toContain('another e-mail address');
	await refused(stranger.accounts.signUp({ invitation: token, email, name: 'New', password: 'short' }), Code.InvalidArgument);
	expect((await signUp(stranger, token, email)).account).toMatchObject({ email, isAdmin: false });
	await stranger.accounts.getMe({}); // signed in by the sign-up

	expect(await refused(signUp(new Browser(world.url), token, email), Code.FailedPrecondition)).toContain('already used');
	expect(await refused(stranger.accounts.checkInvitation({ token }), Code.FailedPrecondition)).toContain('already used');
	const { invitations } = await admin.accounts.listInvitations({});
	expect(invitations.map((i) => [i.email, i.usedAt !== undefined])).toEqual([[email, true]]);
	await refused(stranger.accounts.createInvitation({}), Code.PermissionDenied);
	await refused(stranger.accounts.listInvitations({}), Code.PermissionDenied);
});

it('takes no invitation that was taken back or is too old', async () => {
	const { admin } = world;
	const invite = async () => {
		const { link, invitation } = await admin.accounts.createInvitation({});
		return { id: invitation!.id, token: new URL(link, world.url).searchParams.get('invitation')! };
	};
	const [old, revoked] = [await invite(), await invite()];
	expect((await admin.accounts.checkInvitation({ token: old.token })).email).toBe('');
	await world.sql`UPDATE invitations SET expires_at = now() WHERE id = ${old.id}`;
	expect(await refused(admin.accounts.checkInvitation({ token: old.token }), Code.FailedPrecondition)).toContain('has expired');
	await admin.accounts.revokeInvitation({ id: revoked.id });
	await refused(admin.accounts.checkInvitation({ token: revoked.token }), Code.NotFound);
	await refused(admin.accounts.revokeInvitation({ id: revoked.id }), Code.NotFound);
});

it('gives a Google login back, but not the only way in', async () => {
	const jean = await world.person();
	expect(await jean.accounts.getGoogleLink({})).toMatchObject({ email: '', hasPassword: true });
	const link = () => world.sql`INSERT INTO google_identities VALUES ('g-123', ${jean.id}, 'jean@gmail.test', now())`;
	await link();
	expect(await jean.accounts.getGoogleLink({})).toMatchObject({ email: 'jean@gmail.test', hasPassword: true });
	await jean.accounts.unlinkGoogle({});
	expect((await jean.accounts.getGoogleLink({})).email).toBe('');

	// An account made with Google has no password; it sets its first one without the old.
	await link();
	await world.sql`UPDATE accounts SET password_hash = '' WHERE id = ${jean.id}`;
	expect((await jean.accounts.getGoogleLink({})).hasPassword).toBe(false);
	expect(await refused(jean.accounts.unlinkGoogle({}), Code.FailedPrecondition)).toContain('set a password first');
	await refused(new Browser(world.url).accounts.signIn({ email: jean.email, password: '' }), Code.Unauthenticated);
	await jean.accounts.changePassword({ newPassword: password });
	await jean.accounts.unlinkGoogle({});
});

it('does not tell by the time it takes that an account has no password', async () => {
	const { id, email } = await world.person();
	await world.sql`UPDATE accounts SET password_hash = '' WHERE id = ${id}`;
	/** The shortest of a few tries: what the work takes when nothing else holds it up. */
	const shortest = async (email: string) => {
		const took: number[] = [];
		// The first is what the service checks for accounts that do not exist.
		for (const password of ['decoy', '', 'x', 'y']) {
			const start = performance.now();
			const words = await refused(new Browser(world.url).accounts.signIn({ email, password }), Code.Unauthenticated);
			took.push(performance.now() - start);
			expect(words).toContain('e-mail or password is wrong');
		}
		return Math.min(...took);
	};
	const nobody = await shortest('nobody@example.test');
	expect(await shortest(email)).toBeGreaterThan(nobody / 2);
});

it('comes back from Google with a code for what went wrong, never with a text', async () => {
	const started = Buffer.from(JSON.stringify({ s: 'state' })).toString('base64url');
	const back = async (query: string, cookie = `mailgate_google=${started}`) => {
		const res = await fetch(world.url + '/auth/google/callback' + query, { headers: { Cookie: cookie }, redirect: 'manual' });
		expect(res.status).toBe(302);
		expect(res.headers.get('set-cookie')).toMatch(/^mailgate_google=;.*Max-Age=0/);
		return res.headers.get('location');
	};
	expect(await back('?state=other')).toBe('/login?error=google_expired');
	expect(await back('?state=state', '')).toBe('/login?error=google_expired');
	expect(await back('?state=state&error=access_denied')).toBe('/login?error=google_cancelled');
});

// At the end: the service of this world is open then.
it('needs no invitation where sign-up is open', async () => {
	await world.restart({ MAILGATE_OPEN_SIGNUP: 'true' });
	const b = new Browser(world.url);
	expect((await b.accounts.getSignInOptions({})).openSignUp).toBe(true);
	await b.accounts.signUp({ email: 'open@example.test', name: 'Open', password });
	expect((await b.accounts.getMe({})).account).toMatchObject({ email: 'open@example.test', isAdmin: false });
	const again = { email: 'open@example.test', name: 'Twin', password };
	await refused(new Browser(world.url).accounts.signUp(again), Code.AlreadyExists);
	// A wrong invitation is still wrong.
	await refused(b.accounts.signUp({ ...again, email: 'x@example.test', invitation: 'made-up' }), Code.NotFound);
});
