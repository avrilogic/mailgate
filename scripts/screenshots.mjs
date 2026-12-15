// Screenshots for README and docu/images, taken from the demo
// (backend/internal/server/demo_test.go). Run from the repository root:
//
//   MAILGATE_DEMO=<dir> go test ./internal/server/ -run TestDemo -timeout 40m   (in backend/, leave it running)
//   node scripts/screenshots.mjs <dir>      (needs playwright-core and a local Chrome)
//
// It signs in with <dir>/signin, writes docu/images/*.png and then the file
// <dir>/stop, which ends the demo.
import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { chromium } from 'playwright-core';

const dir = process.argv[2];
const [email, password] = readFileSync(join(dir, 'signin'), 'utf8').trim().split('\n');
const base = 'http://127.0.0.1:8899';
const out = (name) => join('docu', 'images', `${name}.png`);

const browser = await chromium.launch({ channel: 'chrome' });
try {
	for (const scheme of ['light', 'dark']) {
		const page = await browser.newPage({ viewport: { width: 1200, height: 560 }, colorScheme: scheme, deviceScaleFactor: 2 });
		await page.goto(`${base}/login`);
		if (scheme === 'light') await shot(page, 'login');
		await page.fill('input[type=email]', email);
		await page.fill('input[type=password]', password);
		await page.click('button[type=submit]');
		await page.waitForURL(`${base}/`);
		if (scheme === 'dark') {
			await page.goto(`${base}/drafts`);
			await shot(page, 'outbox-dark');
			await page.close();
			continue;
		}
		await shot(page, 'mailboxes');
		await page.goto(`${base}/drafts`);
		await shot(page, 'outbox');
		await page.goto(`${base}/connections`);
		await shot(page, 'agents');
		await page.goto(`${base}/activity`);
		await shot(page, 'activity');
		await page.goto(`${base}/`);
		await page.getByRole('link', { name: 'Work' }).first().click();
		await page.waitForURL(/\/mailboxes\//);
		await shot(page, 'mailbox-settings');
		await page.close();
	}
} finally {
	await browser.close();
	writeFileSync(join(dir, 'stop'), '');
}

async function shot(page, name) {
	// No networkidle: the live updates keep a stream open.
	await page.waitForTimeout(1200);
	await page.screenshot({ path: out(name), fullPage: true });
	console.log('wrote', out(name));
}
