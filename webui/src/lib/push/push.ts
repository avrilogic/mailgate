import { push } from '#lib/api.js';

/** Whether this browser can get notifications at all. */
export function supported(): boolean {
	return typeof navigator !== 'undefined' && 'serviceWorker' in navigator && 'PushManager' in window && 'Notification' in window;
}

function key(base64url: string): Uint8Array<ArrayBuffer> {
	const raw = atob(base64url.replace(/-/g, '+').replace(/_/g, '/') + '='.repeat((4 - (base64url.length % 4)) % 4));
	const out = new Uint8Array(new ArrayBuffer(raw.length));
	for (let i = 0; i < raw.length; i++) out[i] = raw.charCodeAt(i);
	return out;
}

/** The subscription of this browser, if any. */
export async function current(): Promise<PushSubscription | null> {
	const reg = await navigator.serviceWorker.ready;
	return reg.pushManager.getSubscription();
}

/** Asks for permission, subscribes and tells the server. */
export async function enable(): Promise<void> {
	const { key: k } = await push.getPushKey({});
	if (!k) throw new Error('Push is not set up on this server.');
	if ((await Notification.requestPermission()) !== 'granted') throw new Error('Notifications are blocked for this site.');
	const reg = await navigator.serviceWorker.ready;
	const sub = await reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: key(k) });
	const j = sub.toJSON();
	await push.subscribe({ endpoint: sub.endpoint, p256dh: j.keys?.p256dh ?? '', auth: j.keys?.auth ?? '' });
}

/** Unsubscribes this browser. */
export async function disable(): Promise<void> {
	const sub = await current();
	if (!sub) return;
	await push.unsubscribe({ endpoint: sub.endpoint });
	await sub.unsubscribe();
}
