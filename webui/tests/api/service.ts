// Runs a backend: one for all the tests that only need the API (setup.ts), or one
// of its own with a schema of its own (world.ts).
//
//   MAILGATE_BIN                 command that runs the backend, e.g. ../backend/target/debug/mailgate
//   MAILGATE_TEST_DATABASE_URL   default: mailgate_test of compose.yml
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';
import postgres from 'postgres';

const database =
	process.env.MAILGATE_TEST_DATABASE_URL ?? 'postgres://mailgate:mailgate@127.0.0.1:5438/mailgate_test?sslmode=disable';

const [bin, ...args] = (process.env.MAILGATE_BIN ?? '').split(' ').filter(Boolean);
if (!bin) throw new Error('set MAILGATE_BIN to the command that runs the backend');

export async function freePort(): Promise<number> {
	const server = createServer();
	await new Promise<void>((done) => server.listen(0, '127.0.0.1', done));
	const { port } = server.address() as AddressInfo;
	await new Promise((done) => server.close(done));
	return port;
}

export type Settings = Record<string, string>;

const settings = (port: number, more: Settings) => ({
	...process.env,
	MAILGATE_DATABASE_URL: database,
	MAILGATE_ADDR: `127.0.0.1:${port}`,
	MAILGATE_COOKIE_SECURE: 'false',
	MAILGATE_PUBLIC_URL: `http://127.0.0.1:${port}`,
	// Nothing in a test goes out to the world: nobody listens there.
	HTTPS_PROXY: 'http://127.0.0.1:9',
	// The same one after a restart.
	MAILGATE_SECRET_KEY: Buffer.alloc(32, 1).toString('base64'),
	...more
});

/** Runs a command to its end, and returns what it says. */
export function command(words: string[], more: Settings = {}): string {
	const options = { env: settings(0, more), timeout: 30_000, stdio: ['ignore', 'pipe', 'pipe'] as 'pipe'[] };
	return execFileSync(bin!, [...args, ...words], { ...options, encoding: 'utf8' });
}

/** Makes an administrator with a command, as on the first day. */
export function createAdmin(more: Settings = {}, email = `admin-${crypto.randomUUID()}@example.test`, name = 'Test admin') {
	const said = command(['create-admin', '--email', email, '--name', name], more);
	const password = said.match(/password \(shown once\): (\S+)/)?.[1];
	if (!password) throw new Error(`no password in: ${said}`);
	return { email, password };
}

export interface Service {
	url: string;
	/** What it logged so far. */
	log: () => string;
	stop: () => Promise<void>;
	/** Ends it in the middle of whatever it does. */
	kill: () => Promise<void>;
}

/** Starts the service, and waits until it is ready. */
export async function startService(more: Settings = {}, port?: number): Promise<Service> {
	port ??= await freePort();
	const url = `http://127.0.0.1:${port}`;
	const backend = spawn(bin!, [...args, 'serve'], { env: settings(port, more), stdio: ['ignore', 'pipe', 'pipe'] });
	let said = '';
	for (const out of [backend.stdout, backend.stderr]) out.setEncoding('utf8').on('data', (text: string) => (said += text));
	const over = once(backend, 'exit');
	const end = async (signal: NodeJS.Signals) => {
		backend.kill(signal);
		await over;
	};
	const [stop, kill, log] = [() => end('SIGTERM'), () => end('SIGKILL'), () => said];
	for (let i = 0; i < 200; i++) {
		if (backend.exitCode !== null) throw new Error(`the backend stopped with code ${backend.exitCode}: ${said}`);
		const up = await fetch(url + '/readyz').then(
			(r) => r.ok,
			() => false
		);
		if (up) return { url, log, stop, kill };
		await new Promise((done) => setTimeout(done, 100));
	}
	await kill();
	throw new Error(`the backend did not become ready within 20 seconds: ${said}`);
}

/** A schema with nothing in it: a service there is alone, and can be looked at. */
export async function ownSchema() {
	const name = `t_${crypto.randomUUID().replaceAll('-', '')}`;
	const sql = postgres(database, { max: 2, onnotice: () => {}, connection: { search_path: name } });
	await sql`CREATE SCHEMA ${sql(name)}`;
	const url = new URL(database);
	url.searchParams.set('options', `-csearch_path=${name}`);
	return {
		url: url.href,
		sql,
		drop: async () => {
			await sql`DROP SCHEMA ${sql(name)} CASCADE`;
			await sql.end();
		}
	};
}
