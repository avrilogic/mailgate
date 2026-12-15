// Starts a backend for the contract tests: the same tests for every backend.
//
//   MAILGATE_BIN                 command that runs the backend, e.g. ../backend/bin/mailgate
//   MAILGATE_TEST_DATABASE_URL   default: mailgate_test of compose.yml
import { execFileSync, spawn, type ChildProcess } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { mkdtempSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { AddressInfo } from 'node:net';
import type { TestProject } from 'vitest/node';

declare module 'vitest' {
	export interface ProvidedContext {
		url: string;
		admin: { email: string; password: string };
	}
}

async function freePort(): Promise<number> {
	const server = createServer();
	await new Promise<void>((done) => server.listen(0, '127.0.0.1', done));
	const { port } = server.address() as AddressInfo;
	await new Promise((done) => server.close(done));
	return port;
}

async function ready(url: string, backend: ChildProcess) {
	for (let i = 0; i < 100; i++) {
		if (backend.exitCode !== null) throw new Error(`the backend stopped with code ${backend.exitCode}`);
		const up = await fetch(url + '/readyz').then(
			(r) => r.ok,
			() => false
		);
		if (up) return;
		await new Promise((done) => setTimeout(done, 100));
	}
	throw new Error('the backend did not become ready within 10 seconds');
}

export default async function setup(project: TestProject) {
	const [bin, ...args] = (process.env.MAILGATE_BIN ?? '').split(' ').filter(Boolean);
	if (!bin) throw new Error('set MAILGATE_BIN to the command that runs the backend');
	const port = await freePort();
	const key = join(mkdtempSync(join(tmpdir(), 'mailgate-')), 'key');
	writeFileSync(key, randomBytes(32));
	const env = {
		...process.env,
		MAILGATE_DATABASE_URL:
			process.env.MAILGATE_TEST_DATABASE_URL ??
			'postgres://mailgate:mailgate@localhost:5438/mailgate_test?sslmode=disable',
		MAILGATE_ADDR: `127.0.0.1:${port}`,
		MAILGATE_COOKIE_SECURE: 'false',
		MAILGATE_PUBLIC_URL: `http://127.0.0.1:${port}`,
		MAILGATE_SECRET_KEY_FILE: key
	};
	// A new admin for every run; the tests create everything else through the
	// API, so runs do not disturb each other in one database.
	const email = `admin-${crypto.randomUUID()}@example.test`;
	const said = execFileSync(bin, [...args, 'create-admin', '--email', email, '--name', 'Test admin'], {
		env,
		encoding: 'utf8'
	});
	const password = said.match(/password \(shown once\): (\S+)/)?.[1];
	if (!password) throw new Error(`no password in: ${said}`);

	const backend = spawn(bin, [...args, 'serve'], { env, stdio: ['ignore', 'inherit', 'inherit'] });
	const url = `http://127.0.0.1:${port}`;
	try {
		await ready(url, backend);
	} catch (err) {
		backend.kill();
		throw err;
	}
	project.provide('url', url);
	project.provide('admin', { email, password });
	return () => void backend.kill();
}
