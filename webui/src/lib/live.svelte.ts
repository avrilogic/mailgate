// Changes of the signed-in person's data, while the page is in the
// foreground (LiveService.Watch). A change is a hint to read again; pages
// subscribe to the topics they show. In the background the stream closes:
// push notifications cover that time, and a page reads again when it comes
// back.
import { Code, ConnectError } from '@connectrpc/connect';
import { accounts, live as client } from './api.js';
import { Topic } from './gen/mailgate/v1/live_pb.js';

type Listener = (id: string) => void;

class Live {
	private listeners = new Map<Topic, Set<Listener>>();
	private abort: AbortController | null = null;
	private retry = 1000;
	private started = false;
	/** Whether the stream is open now. */
	connected = $state(false);

	/** Calls fn for every change of the topic until the returned function is called. */
	on(topic: Topic, fn: Listener): () => void {
		if (!this.listeners.has(topic)) this.listeners.set(topic, new Set());
		this.listeners.get(topic)!.add(fn);
		return () => this.listeners.get(topic)?.delete(fn);
	}

	private emit(topic: Topic, id: string) {
		for (const fn of this.listeners.get(topic) ?? []) fn(id);
	}

	/** Starts following the page's visibility; call once after signing in. */
	start() {
		if (this.started || typeof document === 'undefined') return;
		this.started = true;
		document.addEventListener('visibilitychange', () => (document.hidden ? this.stop() : this.connect(true)));
		if (!document.hidden) this.connect(false);
	}

	private stop() {
		this.abort?.abort();
		this.abort = null;
		this.connected = false;
	}

	private async connect(returning: boolean) {
		if (this.abort) return;
		const abort = new AbortController();
		this.abort = abort;
		// Back from the background: everything may have changed meanwhile.
		if (returning) for (const t of this.listeners.keys()) this.emit(t, '');
		try {
			for await (const m of client.watch({}, { signal: abort.signal })) {
				this.connected = true;
				this.retry = 1000;
				if (m.topic !== Topic.UNSPECIFIED) this.emit(m.topic, m.id);
			}
		} catch (err) {
			// Closed, offline or signed out: try again below. The end of the
			// session arrives inside the stream, where api.ts does not see it;
			// a plain call takes the browser to the login page.
			if (ConnectError.from(err).code === Code.Unauthenticated) await accounts.getMe({}).catch(() => {});
		}
		this.connected = false;
		if (this.abort !== abort || abort.signal.aborted) return;
		this.abort = null;
		const wait = this.retry;
		this.retry = Math.min(this.retry * 2, 30000);
		setTimeout(() => {
			if (!document.hidden) this.connect(true);
		}, wait);
	}
}

export const live = new Live();
export { Topic };
