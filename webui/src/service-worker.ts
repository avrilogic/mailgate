/// <reference types="@sveltejs/kit" />
/// <reference no-default-lib="true"/>
/// <reference lib="esnext" />
/// <reference lib="webworker" />

// Only for notifications: a draft waits for approval. Nothing is cached, so
// the app is always the one the server has.
const sw = self as unknown as ServiceWorkerGlobalScope;

type Message = { title: string; body: string; url: string; tag?: string; draft_id?: string; version?: number };

sw.addEventListener('install', () => sw.skipWaiting());
sw.addEventListener('activate', (e) => e.waitUntil(sw.clients.claim()));

sw.addEventListener('push', (e) => {
	let m: Message;
	try {
		m = e.data?.json() as Message;
	} catch {
		return;
	}
	const actions = m.draft_id
		? [
				{ action: 'approve', title: 'Approve and send' },
				{ action: 'open', title: 'Open' }
			]
		: [];
	e.waitUntil(
		sw.registration.showNotification(m.title, {
			body: m.body,
			tag: m.tag,
			icon: '/icon-192.png',
			badge: '/badge-96.png',
			data: m,
			requireInteraction: !!m.draft_id,
			// Not in every browser's types yet.
			...({ actions } as object)
		})
	);
});

async function approve(m: Message): Promise<string> {
	const r = await fetch('/mailgate.v1.DraftService/ApproveDraft', {
		method: 'POST',
		credentials: 'same-origin',
		headers: { 'Content-Type': 'application/json' },
		body: JSON.stringify({ id: m.draft_id, version: String(m.version) })
	});
	if (r.status === 401) throw new Error('signed out');
	const body = await r.json();
	if (!r.ok) return body.message ?? 'Not sent.';
	return body.draft?.state === 'DRAFT_STATE_SENT' ? 'Sent.' : `Not sent: ${body.draft?.lastError ?? 'unknown error'}`;
}

async function open(url: string) {
	const all = await sw.clients.matchAll({ type: 'window', includeUncontrolled: true });
	for (const c of all) {
		if (new URL(c.url).origin === sw.location.origin) {
			await (c as WindowClient).focus();
			await (c as WindowClient).navigate(url);
			return;
		}
	}
	await sw.clients.openWindow(url);
}

sw.addEventListener('notificationclick', (e) => {
	const m = e.notification.data as Message;
	e.notification.close();
	if (e.action === 'approve' && m.draft_id) {
		e.waitUntil(
			approve(m).then(
				(text) => sw.registration.showNotification(m.title.replace(/^Approve sending\? /, ''), { body: text, tag: m.tag }),
				() => open(m.url)
			)
		);
		return;
	}
	e.waitUntil(open(m.url || '/drafts'));
});
