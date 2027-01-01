// Starts a backend for the contract tests: the same tests for every backend.
import { randomBytes } from 'node:crypto';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { TestProject } from 'vitest/node';
import { createAdmin, startService } from './service.js';

declare module 'vitest' {
	export interface ProvidedContext {
		url: string;
		admin: { email: string; password: string };
	}
}

export default async function setup(project: TestProject) {
	// A new admin for every run; the tests create everything else through the
	// API, so runs do not disturb each other in one database.
	const admin = createAdmin();
	const dir = mkdtempSync(join(tmpdir(), 'mailgate-'));
	const key = join(dir, 'key');
	writeFileSync(key, randomBytes(32));
	const service = await startService({ MAILGATE_SECRET_KEY: '', MAILGATE_SECRET_KEY_FILE: key });
	project.provide('url', service.url);
	project.provide('admin', admin);
	return async () => {
		await service.stop();
		rmSync(dir, { recursive: true, force: true });
	};
}
