// A real IMAP server (implicit TLS) and a real SMTP server (STARTTLS) on
// 127.0.0.1 with one mailbox in memory, for the contract tests. They follow
// RFC 3501 and RFC 5321, not one client; `capabilities` and EHLO name only what
// works. Mail is bytes: every string here is latin1, one character per byte.
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { createServer, type AddressInfo, type Server, type Socket } from 'node:net';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { createSecureContext, createServer as createTLSServer, TLSSocket, type SecureContext } from 'node:tls';
import { generate } from 'selfsigned';

export const user = 'jean@example.test';
export const password = 'app-password';

/** A message the SMTP server took. */
export interface Sent {
	from: string;
	to: string[];
	data: string;
}

/** A message in a folder. */
export interface Stored {
	uid: number;
	flags: string[];
	raw: string;
}

export class MailServers {
	/** Starts the servers; with maxMessage, SMTP announces and enforces SIZE. */
	static async start(options: { maxMessage?: number } = {}): Promise<MailServers> {
		const s = new MailServers(await (certificate ??= makeCertificate()), options.maxMessage ?? 0);
		for (const server of s.servers) {
			await new Promise<void>((done) => server.listen(0, '127.0.0.1', done));
			s.listening.push((server.address() as AddressInfo).port);
		}
		return s;
	}

	/** The certificate to trust, for SSL_CERT_FILE of the backend. */
	readonly caFile: string;
	readonly sent: Sent[] = [];
	private readonly folders = new Map(['INBOX', 'Drafts', 'Sent', 'Trash', 'Archive'].map((name, i) => [name, new Folder(name, i)]));
	private readonly servers: Server[];
	private readonly listening: number[] = [];
	private readonly sockets = new Set<Socket>();
	private stuckCount = 0;
	private stuckWaiting: { n: number; done: () => void }[] = [];

	private constructor({ ca, key, cert }: Certificate, maxMessage: number) {
		this.caFile = join(mkdtempSync(join(tmpdir(), 'mailgate-ca-')), 'ca.pem');
		writeFileSync(this.caFile, ca);
		const context = createSecureContext({ key, cert });
		const serve = (session: { run(): Promise<void> }, socket: Socket) =>
			session.run().catch((err) => {
				if (!(err instanceof Closed)) console.error('mail server:', err);
				socket.destroy();
			});
		this.servers = [
			createTLSServer({ key, cert }, (socket) => serve(new ImapSession(socket, this.folders), socket)),
			createServer((socket) => serve(new SmtpSession(socket, context, maxMessage, this.sent), socket)),
			createServer(() => {
				this.stuckCount++;
				this.stuckWaiting.filter((w) => w.n <= this.stuckCount).forEach((w) => w.done());
			})
		];
		for (const server of this.servers) {
			server.on('connection', (socket: Socket) => {
				this.sockets.add(socket);
				socket.on('error', () => {}).on('close', () => this.sockets.delete(socket));
			});
		}
	}

	get imapPort(): number {
		return this.listening[0]!;
	}
	get smtpPort(): number {
		return this.listening[1]!;
	}
	/** Takes connections and never says a word. */
	get stuckPort(): number {
		return this.listening[2]!;
	}

	/** All ports, for MAILGATE_MAIL_PORTS. */
	ports(): string {
		return this.listening.join(',');
	}

	/** Resolves when the stuck port got its n-th connection in total. */
	stuck(n = 1): Promise<void> {
		if (this.stuckCount >= n) return Promise.resolve();
		return new Promise((done) => this.stuckWaiting.push({ n, done }));
	}

	/** Puts a message into a folder and returns its UID. */
	add(folder: string, raw: string, ...flags: string[]): number {
		if (/[^\0-\xff]/.test(raw)) throw new Error('raw has to be a latin1 string: Buffer.from(text).toString("latin1")');
		return this.folder(folder).add(raw, flags.map(canonical)).uid;
	}

	messages(folder: string): Stored[] {
		return this.folder(folder).messages.map(({ uid, flags, raw }) => ({ uid, flags: [...flags], raw }));
	}

	async stop(): Promise<void> {
		const closed = this.servers.map((server) => new Promise((done) => server.close(done)));
		for (const socket of this.sockets) socket.destroy();
		await Promise.all(closed);
		rmSync(dirname(this.caFile), { recursive: true, force: true });
	}

	private folder(name: string): Folder {
		const f = this.folders.get(name);
		if (!f) throw new Error(`there is no folder ${name}`);
		return f;
	}
}

interface Certificate {
	ca: string;
	key: string;
	cert: string;
}

let certificate: Promise<Certificate> | undefined;

// A CA and a server certificate signed by it: webpki refuses a CA certificate
// that a server shows as its own.
async function makeCertificate(): Promise<Certificate> {
	const day = 24 * 60 * 60 * 1000;
	const dates = { notBeforeDate: new Date(Date.now() - day), notAfterDate: new Date(Date.now() + day) };
	const common = { keyType: 'ec', curve: 'P-256', algorithm: 'sha256', ...dates } as const;
	const ca = await generate([{ name: 'commonName', value: 'mailgate test CA' }], {
		...common,
		extensions: [
			{ name: 'basicConstraints', cA: true, critical: true },
			{ name: 'keyUsage', keyCertSign: true, cRLSign: true, critical: true }
		]
	});
	const server = await generate([{ name: 'commonName', value: 'localhost' }], {
		...common,
		ca: { key: ca.private, cert: ca.cert },
		extensions: [
			{ name: 'basicConstraints', cA: false, critical: true },
			{ name: 'keyUsage', digitalSignature: true, critical: true },
			{ name: 'extKeyUsage', serverAuth: true },
			{ name: 'subjectAltName', altNames: [{ type: 2, value: 'localhost' }, { type: 7, ip: '127.0.0.1' }] }
		]
	});
	return { ca: ca.cert, key: server.private, cert: server.cert };
}

// --- Input -----------------------------------------------------------------

/** The other side closed the connection. */
class Closed extends Error {}

/** What a socket sends, read by delimiter or by count. */
class Input {
	private chunks: Buffer[] = [];
	private size = 0;
	private ended = false;
	private wake = () => {};

	constructor(private readonly socket: Socket) {
		const end = () => {
			this.ended = true;
			this.wake();
		};
		socket.on('data', this.onData).on('end', end).on('close', end);
	}

	private onData = (chunk: Buffer) => {
		this.chunks.push(chunk);
		this.size += chunk.length;
		this.wake();
	};

	/** Everything up to and with the delimiter. */
	async until(end: string): Promise<string> {
		let tail = Buffer.alloc(0);
		for (let i = 0, before = 0; ; i++) {
			while (i >= this.chunks.length) await this.more();
			const seen = Buffer.concat([tail, this.chunks[i]!]);
			const at = seen.indexOf(end);
			if (at >= 0) return this.take(before - tail.length + at + end.length);
			before += this.chunks[i]!.length;
			tail = seen.subarray(Math.max(0, seen.length - end.length + 1));
		}
	}

	async take(n: number): Promise<string> {
		while (this.size < n) await this.more();
		const all = Buffer.concat(this.chunks);
		this.chunks = [all.subarray(n)];
		this.size -= n;
		return all.toString('latin1', 0, n);
	}

	async line(): Promise<string> {
		return (await this.until('\r\n')).slice(0, -2);
	}

	unread(s: string) {
		this.chunks.unshift(Buffer.from(s, 'latin1'));
		this.size += s.length;
	}

	/** Leaves the socket to someone else. */
	detach() {
		this.socket.off('data', this.onData).pause();
	}

	private async more() {
		if (this.ended) throw new Closed();
		await new Promise<void>((done) => (this.wake = done));
	}
}

// --- SMTP ------------------------------------------------------------------

const tooLarge = '552 5.3.4 Maximum message size exceeded';

/** Checks a SASL PLAIN response: authzid NUL authcid NUL password. */
function plainLogin(response: string): boolean {
	const [, name, secret] = Buffer.from(response, 'base64').toString().split('\0');
	return name === user && secret === password;
}

class SmtpSession {
	private input: Input;
	private tls = false;
	private loggedIn = false;
	private from: string | undefined;
	private to: string[] = [];

	constructor(
		private socket: Socket,
		private readonly context: SecureContext,
		private readonly maxMessage: number,
		private readonly sent: Sent[]
	) {
		this.input = new Input(socket);
	}

	async run() {
		this.reply('220 localhost ESMTP ready');
		for (;;) {
			const line = await this.input.line();
			const verb = line.split(' ', 1)[0]!.toUpperCase();
			const answer = await this.execute(verb, line.slice(verb.length + 1));
			this.reply(answer);
			if (verb === 'QUIT') return void this.socket.end();
			if (verb === 'STARTTLS' && answer.startsWith('220')) this.secure();
		}
	}

	private reply(line: string) {
		this.socket.write(line + '\r\n', 'latin1');
	}

	/** What the client said before TLS is forgotten (RFC 3207). */
	private secure() {
		this.input.detach();
		this.socket = new TLSSocket(this.socket, { isServer: true, secureContext: this.context }).on('error', () => {});
		this.input = new Input(this.socket);
		this.tls = true;
		this.reset();
	}

	private reset() {
		this.from = undefined;
		this.to = [];
	}

	private async execute(verb: string, rest: string): Promise<string> {
		switch (verb) {
			case 'EHLO': {
				this.reset();
				const lines = ['localhost', 'PIPELINING', '8BITMIME', 'ENHANCEDSTATUSCODES'];
				if (this.maxMessage) lines.push(`SIZE ${this.maxMessage}`);
				return lines.map((l) => `250-${l}\r\n`).join('') + (this.tls ? '250 AUTH PLAIN' : '250 STARTTLS');
			}
			case 'HELO':
			case 'RSET':
				this.reset();
				return '250 OK';
			case 'STARTTLS':
				return this.tls ? '503 5.5.1 TLS is already on' : '220 2.0.0 Go ahead';
			case 'AUTH':
				return this.auth(rest);
			case 'MAIL':
				return this.mail(rest);
			case 'RCPT': {
				const to = /^TO:\s*<([^<>]+)>$/i.exec(rest)?.[1];
				if (this.from === undefined) return '503 5.5.1 MAIL first';
				if (!to) return '501 5.5.4 Syntax: RCPT TO:<address>';
				if (to === 'refuse@example.test') return '550 5.1.1 No such user';
				this.to.push(to);
				return '250 2.1.5 OK';
			}
			case 'DATA':
				return this.data();
			case 'NOOP':
				return '250 2.0.0 OK';
			case 'QUIT':
				return '221 2.0.0 Bye';
			default:
				return '500 5.5.2 Unknown command';
		}
	}

	private async auth(rest: string): Promise<string> {
		const [mechanism, initial] = rest.split(' ');
		if (!this.tls) return '538 5.7.11 STARTTLS first';
		if (this.loggedIn || this.from !== undefined) return '503 5.5.1 Not now';
		if (mechanism?.toUpperCase() !== 'PLAIN') return '504 5.5.4 Only PLAIN';
		if (!initial) this.reply('334 ');
		const response = initial || (await this.input.line());
		if (response === '*') return '501 5.7.0 Cancelled';
		this.loggedIn = plainLogin(response);
		return this.loggedIn ? '235 2.7.0 Authentication succeeded' : '535 5.7.8 Authentication failed';
	}

	private mail(rest: string): string {
		const m = /^FROM:\s*<([^<>]*)>((?: \S+)*)$/i.exec(rest);
		if (!this.loggedIn) return '530 5.7.0 Authentication required';
		if (this.from !== undefined) return '503 5.5.1 One message at a time';
		if (!m) return '501 5.5.4 Syntax: MAIL FROM:<address>';
		for (const param of m[2]!.toUpperCase().split(' ').filter(Boolean)) {
			const size = this.maxMessage ? /^SIZE=(\d+)$/.exec(param) : null;
			if (!size && !/^BODY=(7BIT|8BITMIME)$/.test(param)) return `555 5.5.4 Unknown parameter ${param}`;
			if (size && Number(size[1]) > this.maxMessage) return tooLarge;
		}
		this.from = m[1]!;
		return '250 2.1.0 OK';
	}

	private async data(): Promise<string> {
		if (!this.to.length) return '503 5.5.1 RCPT first';
		this.reply('354 End with <CRLF>.<CRLF>');
		// The CRLF of the command counts as the one before a lone dot.
		this.input.unread('\r\n');
		const data = (await this.input.until('\r\n.\r\n')).slice(0, -3).replace(/\r\n\./g, '\r\n').slice(2);
		const message = { from: this.from!, to: this.to, data };
		this.reset();
		if (this.maxMessage && data.length > this.maxMessage) return tooLarge;
		this.sent.push(message);
		return '250 2.0.0 OK: queued';
	}
}

// --- Folders ---------------------------------------------------------------

const systemFlags = ['\\Answered', '\\Flagged', '\\Deleted', '\\Seen', '\\Draft'];
const months = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();

/** The usual spelling of a system flag; keywords stay as they are. */
function canonical(flag: string): string {
	const known = systemFlags.find((f) => same(f, flag));
	if (!known && flag.startsWith('\\')) throw new Refusal('BAD', `Unknown system flag ${flag}`);
	return known ?? flag;
}

/** The time as IMAP writes it. */
function now(): string {
	const [, y, m, d, time] = /^(\d+)-(\d+)-(\d+)T([\d:]+)/.exec(new Date().toISOString())!;
	return `${d}-${months[Number(m) - 1]}-${y} ${time} +0000`;
}

class Message implements Stored {
	flags: string[] = [];
	private parsed: Part | undefined;

	constructor(
		readonly uid: number,
		flags: string[],
		readonly raw: string,
		/** The internal date. */
		readonly date: string
	) {
		this.mark(flags, true);
	}

	get root(): Part {
		return (this.parsed ??= parse(this.raw));
	}

	has(flag: string): boolean {
		return this.flags.some((f) => same(f, flag));
	}

	mark(flags: string[], on: boolean) {
		for (const flag of flags) {
			this.flags = this.flags.filter((f) => !same(f, flag));
			if (on) this.flags.push(flag);
		}
	}
}

class Folder {
	readonly validity: number;
	next = 1;
	messages: Message[] = [];

	constructor(
		readonly name: string,
		i: number
	) {
		this.validity = Math.floor(Date.now() / 1000) + i;
	}

	add(raw: string, flags: string[], date = now()): Message {
		const m = new Message(this.next++, flags, raw, date);
		this.messages.push(m);
		return m;
	}

	remove(gone: Message[]) {
		this.messages = this.messages.filter((m) => !gone.includes(m));
	}
}

// --- IMAP ------------------------------------------------------------------

const capabilities =
	'IMAP4rev1 LITERAL+ SASL-IR ID ENABLE UNSELECT UIDPLUS MOVE ESEARCH CHILDREN SPECIAL-USE LIST-EXTENDED LIST-STATUS STATUS=SIZE';

/** A command answered with NO or BAD. */
class Refusal extends Error {
	constructor(
		readonly status: 'NO' | 'BAD',
		text: string
	) {
		super(text);
	}
}

const numberSet = /(?:[1-9]\d*|\*)(?::(?:[1-9]\d*|\*))?(?:,(?:[1-9]\d*|\*)(?::(?:[1-9]\d*|\*))?)*/y;
const atom = /[^\0-\x20\x7f-\xff(){%*"\\\]]+/y;
const astring = /[^\0-\x20\x7f-\xff(){%*"\\]+/y;
const listPattern = /[^\0-\x20\x7f-\xff(){"\\]+/y;

/** The arguments of one command; whatever does not fit is a BAD. */
class Args {
	private at = 0;
	constructor(private readonly text: string) {}

	/** Takes what a sticky pattern matches here, if it does. */
	accept(pattern: RegExp): RegExpExecArray | null {
		pattern.lastIndex = this.at;
		const m = pattern.exec(this.text);
		if (m) this.at += m[0].length;
		return m;
	}

	expect(pattern: RegExp): string {
		const m = this.accept(pattern);
		if (!m) throw new Refusal('BAD', `Syntax error at character ${this.at + 1} of the arguments`);
		return m[0];
	}

	space() {
		this.expect(/ /y);
	}

	end() {
		this.expect(/$/y);
	}

	/** A literal, a quoted string or else an atom. */
	string(bare = astring): string {
		const size = this.accept(/\{(\d+)\+?\}\r\n/y)?.[1];
		if (size) {
			this.at += Number(size);
			return this.text.slice(this.at - Number(size), this.at);
		}
		const quoted = this.accept(/"((?:[^"\\\0\r\n\x80-\xff]|\\["\\])*)"/y);
		return quoted ? quoted[1]!.replace(/\\(.)/g, '$1') : this.expect(bare);
	}

	/** The next argument: a space and a string. */
	next(bare = astring): string {
		this.space();
		return this.string(bare);
	}

	get atList(): boolean {
		return this.text[this.at] === '(';
	}

	list<T>(item: () => T): T[] {
		const out: T[] = [];
		this.expect(/\(/y);
		while (!this.accept(/\)/y)) {
			if (out.length) this.space();
			out.push(item());
		}
		return out;
	}

	words(): string[] {
		return this.list(() => this.expect(atom).toUpperCase());
	}
}

const early = ['CAPABILITY', 'NOOP', 'LOGOUT', 'ID', 'LOGIN', 'AUTHENTICATE'];
const numbered = ['SEARCH', 'FETCH', 'STORE', 'COPY', 'MOVE', 'EXPUNGE'];
const inMailbox = [...numbered, 'CHECK', 'CLOSE', 'UNSELECT'];
const withoutArgs = ['CAPABILITY', 'NOOP', 'LOGOUT', 'CHECK', 'CLOSE', 'UNSELECT'];
const listOptions = ['SUBSCRIBED', 'RECURSIVEMATCH', 'REMOTE', 'SPECIAL-USE', 'CHILDREN', 'STATUS'];

class ImapSession {
	private readonly input: Input;
	private out: string[] = [];
	private loggedIn = false;
	/** The open folder and its messages as this client knows them. */
	private open: { folder: Folder; readOnly: boolean; view: Message[] } | undefined;

	constructor(
		private readonly socket: Socket,
		private readonly folders: Map<string, Folder>
	) {
		this.input = new Input(socket);
	}

	async run() {
		this.say(`* OK [CAPABILITY ${capabilities} AUTH=PLAIN] ready`);
		for (;;) {
			this.flush();
			const line = await this.command();
			const m = /^([^\0-\x20\x7f-\xff(){%*"\\+]+) (UID )?([A-Z]+)/i.exec(line);
			if (!m) {
				this.say('* BAD No command');
				continue;
			}
			const tag = m[1]!;
			const uid = Boolean(m[2]);
			const name = m[3]!.toUpperCase();
			try {
				const done = await this.execute(name, uid, new Args(line.slice(m[0].length)), tag);
				// Expunges would shift the numbers of these (RFC 3501, 7.4.1).
				this.update(uid || !['FETCH', 'STORE', 'SEARCH'].includes(name));
				this.say(`${tag} OK ${done ?? `${name} completed`}`);
			} catch (err) {
				if (!(err instanceof Refusal)) throw err;
				this.say(`${tag} ${err.status} ${err.message}`);
			}
			if (name === 'LOGOUT') break;
		}
		this.flush();
		this.socket.end();
	}

	private say(line: string) {
		this.out.push(line, '\r\n');
	}

	private flush() {
		this.socket.write(this.out.join(''), 'latin1');
		this.out = [];
	}

	/** One command with its literals, each still behind its {length}. */
	private async command(): Promise<string> {
		for (let text = ''; ; ) {
			const line = await this.input.line();
			text += line;
			const literal = /\{(\d+)(\+?)\}$/.exec(line);
			if (!literal) return text;
			if (!literal[2]) {
				this.say('+ Ready for the literal');
				this.flush();
			}
			text += '\r\n' + (await this.input.take(Number(literal[1])));
		}
	}

	/** Tells the client what changed in the open folder. */
	private update(expunge: boolean) {
		if (!this.open) return;
		const { folder, view } = this.open;
		for (let i = view.length - 1; expunge && i >= 0; i--) {
			if (folder.messages.includes(view[i]!)) continue;
			view.splice(i, 1);
			this.say(`* ${i + 1} EXPUNGE`);
		}
		const fresh = folder.messages.filter((m) => !view.includes(m));
		if (fresh.length) this.say(`* ${view.push(...fresh)} EXISTS`);
	}

	private mailbox(name: string, code = 'NONEXISTENT'): Folder {
		const folder = this.folders.get(same(name, 'INBOX') ? 'INBOX' : name);
		if (!folder) throw new Refusal('NO', `[${code}] No such mailbox`);
		return folder;
	}

	/** The open folder, to change it. */
	private writable() {
		if (this.open!.readOnly) throw new Refusal('NO', '[READ-ONLY] The mailbox is open read-only');
		return this.open!;
	}

	/** The next argument: the messages a set names, with their sequence numbers. */
	private pick(a: Args, uid: boolean): [Message, number][] {
		a.space();
		const { view } = this.open!;
		const has = inSet(a.expect(numberSet), uid ? (view.at(-1)?.uid ?? 0) : view.length);
		return view.map((m, i): [Message, number] => [m, i + 1]).filter(([m, n]) => has(uid ? m.uid : n));
	}

	/** Runs a command; the result is the text after the tagged OK. */
	private async execute(name: string, uid: boolean, a: Args, tag: string): Promise<string | void> {
		if (!this.loggedIn && !early.includes(name)) throw new Refusal('BAD', 'Log in first');
		if (!this.open && inMailbox.includes(name)) throw new Refusal('BAD', 'Select a mailbox first');
		if (uid && !numbered.includes(name)) throw new Refusal('BAD', `There is no UID ${name}`);
		if (withoutArgs.includes(name)) a.end();
		switch (name) {
			case 'NOOP':
			case 'CHECK':
				return;
			case 'CAPABILITY':
				return this.say(`* CAPABILITY ${capabilities}${this.loggedIn ? '' : ' AUTH=PLAIN'}`);
			case 'LOGOUT':
				return this.say('* BYE See you');
			case 'ID':
				if (!a.accept(/ NIL$/iy)) a.space(), a.list(() => a.string());
				a.end();
				return this.say('* ID ("name" "mailgate test server")');
			case 'LOGIN': {
				const [name, secret] = [a.next(), a.next()];
				a.end();
				return this.login(name === user && secret === password);
			}
			case 'AUTHENTICATE':
				return this.authenticate(a);
			case 'ENABLE':
				// An unknown extension is no error, and none of these has to be enabled.
				do a.next(atom);
				while (!a.accept(/$/y));
				return this.say('* ENABLED');
			case 'LIST':
				return this.list(a);
			case 'LSUB': {
				const match = matcher(a.next(), [a.next(listPattern)]);
				a.end();
				for (const f of this.folders.values()) if (match(f.name)) this.say(`* LSUB () "/" ${quote(f.name)}`);
				return;
			}
			case 'STATUS': {
				const folder = this.mailbox(a.next());
				a.space();
				const items = a.words();
				a.end();
				return this.say(status(folder, items));
			}
			case 'SELECT':
			case 'EXAMINE':
				return this.select(a, name === 'EXAMINE');
			case 'CLOSE':
			case 'UNSELECT':
				if (name === 'CLOSE' && !this.open!.readOnly) this.expunge(this.open!.view);
				this.open = undefined;
				return;
			case 'EXPUNGE': {
				const chosen = uid ? this.pick(a, true).map(([m]) => m) : this.open!.view;
				a.end();
				return this.expunge(chosen);
			}
			case 'APPEND':
				return this.append(a);
			case 'SEARCH':
				return this.search(a, uid, tag);
			case 'FETCH':
				return this.fetch(a, uid);
			case 'STORE':
				return this.store(a, uid);
			case 'COPY':
			case 'MOVE':
				return this.copy(a, uid, name === 'MOVE');
			case 'CREATE':
			case 'DELETE':
			case 'RENAME':
			case 'SUBSCRIBE':
			case 'UNSUBSCRIBE':
				throw new Refusal('NO', '[CANNOT] The folders of this server are fixed');
			default:
				throw new Refusal('BAD', `Unknown command ${name}`);
		}
	}

	private login(ok: boolean): string {
		if (this.loggedIn) throw new Refusal('BAD', 'Already logged in');
		if (!ok) throw new Refusal('NO', '[AUTHENTICATIONFAILED] Authentication failed');
		this.loggedIn = true;
		return `[CAPABILITY ${capabilities}] Logged in`;
	}

	private async authenticate(a: Args): Promise<string> {
		if (!same(a.next(atom), 'PLAIN')) throw new Refusal('NO', '[CANNOT] Only PLAIN');
		let response = a.accept(/ ([A-Za-z0-9+/=]+)/y)?.[1];
		a.end();
		if (!response) {
			this.say('+ ');
			this.flush();
			response = await this.input.line();
			if (response === '*') throw new Refusal('BAD', 'Cancelled');
		}
		return this.login(plainLogin(response));
	}

	/** LIST with the selection and return options of RFC 5258, 5819 and 6154. */
	private list(a: Args) {
		a.space();
		const select = a.atList ? a.words() : undefined;
		if (select) a.space();
		const reference = a.string();
		a.space();
		const patterns = a.atList ? a.list(() => a.string(listPattern)) : [a.string(listPattern)];
		let items: string[] | undefined;
		const option = () => {
			const name = a.expect(atom).toUpperCase();
			if (name === 'STATUS') a.space(), (items = a.words());
			return name;
		};
		const wanted = a.accept(/ RETURN /iy) ? a.list(option) : [];
		a.end();
		const unknown = [...(select ?? []), ...wanted].find((o) => !listOptions.includes(o));
		if (unknown) throw new Refusal('BAD', `Unknown option ${unknown}`);
		if (!select && patterns.join() === '') return this.say('* LIST (\\Noselect) "/" ""');
		if (select?.includes('SPECIAL-USE')) return; // no folder has one
		const subscribed = select?.includes('SUBSCRIBED') || wanted.includes('SUBSCRIBED') ? ' \\Subscribed' : '';
		const match = matcher(reference, patterns);
		for (const f of this.folders.values()) {
			if (!match(f.name)) continue;
			this.say(`* LIST (\\HasNoChildren${subscribed}) "/" ${quote(f.name)}`);
			if (items) this.say(status(f, items));
		}
	}

	private select(a: Args, readOnly: boolean): string {
		const name = a.next();
		a.end();
		this.open = undefined; // also when the new one does not exist
		const folder = this.mailbox(name);
		const view = [...folder.messages];
		this.open = { folder, readOnly, view };
		const unseen = view.findIndex((m) => !m.has('\\Seen'));
		const flags = [...new Set([...systemFlags, ...view.flatMap((m) => m.flags)])].join(' ');
		this.say(`* FLAGS (${flags})`);
		this.say(`* ${view.length} EXISTS`);
		this.say('* 0 RECENT');
		if (unseen >= 0) this.say(`* OK [UNSEEN ${unseen + 1}] First unseen`);
		this.say(`* OK [PERMANENTFLAGS (${readOnly ? '' : `${flags} \\*`})] Flags that stay`);
		this.say(`* OK [UIDVALIDITY ${folder.validity}] UIDs valid`);
		this.say(`* OK [UIDNEXT ${folder.next}] Next UID`);
		return `[READ-${readOnly ? 'ONLY' : 'WRITE'}] Selected`;
	}

	/** Removes those of them that are \Deleted; update() tells the client. */
	private expunge(chosen: Message[]) {
		this.writable().folder.remove(chosen.filter((m) => m.has('\\Deleted')));
	}

	private flags(a: Args): string[] {
		const flag = () => canonical((a.accept(/\\/y)?.[0] ?? '') + a.expect(atom));
		if (a.atList) return a.list(flag);
		const out = [flag()];
		while (a.accept(/ /y)) out.push(flag());
		return out;
	}

	private append(a: Args): string {
		const name = a.next();
		a.space();
		const flags = a.atList ? this.flags(a) : undefined;
		if (flags) a.space();
		const date = a.accept(/"([ \d]\d-[a-z]{3}-\d{4} \d\d:\d\d:\d\d [+-]\d{4})" /iy)?.[1];
		a.expect(/(?=\{)/y);
		const raw = a.string();
		a.end();
		const folder = this.mailbox(name, 'TRYCREATE');
		return `[APPENDUID ${folder.validity} ${folder.add(raw, flags ?? [], date).uid}] Appended`;
	}

	private copy(a: Args, uid: boolean, move: boolean): string | void {
		const from = this.pick(a, uid).map(([m]) => m);
		const to = this.mailbox(a.next(), 'TRYCREATE');
		a.end();
		if (move) this.writable();
		if (!from.length) return;
		const copies = from.map((m) => to.add(m.raw, m.flags, m.date));
		const done = `[COPYUID ${to.validity} ${ranges(from.map((m) => m.uid))} ${ranges(copies.map((m) => m.uid))}] Copied`;
		if (!move) return done;
		this.say(`* OK ${done}`);
		this.open!.folder.remove(from);
	}

	private store(a: Args, uid: boolean) {
		const chosen = this.pick(a, uid);
		const how = a.expect(/ [+-]?FLAGS(?:\.SILENT)? /iy).toUpperCase();
		const flags = this.flags(a);
		a.end();
		this.writable();
		for (const [m, n] of chosen) {
			if (how.startsWith(' F')) m.flags = [];
			m.mark(flags, how[1] !== '-');
			if (!how.includes('SILENT')) this.say(`* ${n} FETCH (${uid ? `UID ${m.uid} ` : ''}FLAGS (${m.flags.join(' ')}))`);
		}
	}

	private search(a: Args, uid: boolean, tag: string) {
		const { view } = this.open!;
		const results = a.accept(/ RETURN (?=\()/iy) ? a.list(() => a.expect(/MIN|MAX|ALL|COUNT/iy).toUpperCase()) : undefined;
		if (a.accept(/ CHARSET/iy) && !/^(utf-8|us-ascii)$/i.test(a.next())) {
			throw new Refusal('NO', '[BADCHARSET (US-ASCII UTF-8)] Unknown charset');
		}
		const all: Condition[] = [];
		do a.space(), all.push(condition(a, view));
		while (!a.accept(/$/y));
		const found = view.flatMap((m, i) => (all.every((c) => c(m, i + 1)) ? [uid ? m.uid : i + 1] : []));
		if (!results) return this.say(['* SEARCH', ...found].join(' '));
		let answer = `* ESEARCH (TAG ${quote(tag)})${uid ? ' UID' : ''}`;
		if (found.length && results.includes('MIN')) answer += ` MIN ${found[0]}`;
		if (found.length && results.includes('MAX')) answer += ` MAX ${found.at(-1)}`;
		if (found.length && (results.includes('ALL') || !results.length)) answer += ` ALL ${ranges(found)}`;
		if (results.includes('COUNT')) answer += ` COUNT ${found.length}`;
		this.say(answer);
	}

	private fetch(a: Args, uid: boolean) {
		const chosen = this.pick(a, uid);
		a.space();
		const macro = macros[a.accept(/(?:ALL|FAST|FULL)$/iy)?.[0].toUpperCase() ?? ''];
		const from = macro ? new Args(`(${macro})`) : a;
		const items = from.atList ? from.list(() => fetchItem(from)) : [fetchItem(from)];
		a.end();
		if (!items.length) throw new Refusal('BAD', 'Nothing to fetch');
		const add = (name: string) => {
			if (!items.some((i) => i.name === name)) items.unshift({ name, show: attributes[name]! });
		};
		if (uid) add('UID');
		if (!this.open!.readOnly && items.some((i) => i.reads) && chosen.some(([m]) => !m.has('\\Seen'))) {
			for (const [m] of chosen) m.mark(['\\Seen'], true);
			add('FLAGS');
		}
		for (const [m, n] of chosen) this.say(`* ${n} FETCH (${items.map((i) => `${i.name} ${i.show(m)}`).join(' ')})`);
	}
}

/** Whether a set like 1:3,7,9:* has a number; * is the largest in use. */
function inSet(set: string, max: number): (n: number) => boolean {
	const parts = set.split(',').map((range) => {
		const [from, to = from] = range.split(':').map((n) => (n === '*' ? max : Number(n)));
		return [Math.min(from!, to!), Math.max(from!, to!)] as const;
	});
	return (n) => parts.some(([from, to]) => n >= from && n <= to);
}

/** Ascending numbers as a set. */
function ranges(numbers: number[]): string {
	const out: [number, number][] = [];
	for (const n of numbers) {
		if (out.at(-1)?.[1] === n - 1) out.at(-1)![1] = n;
		else out.push([n, n]);
	}
	return out.map(([from, to]) => (from === to ? from : `${from}:${to}`)).join(',');
}

const escape = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

/** Matches folder names: * is anything, % anything within one level. */
function matcher(reference: string, patterns: string[]): (name: string) => boolean {
	const all = patterns.map((p) => {
		const text = escape(reference + p).replace(/\\\*/g, '.*').replace(/%/g, '[^/]*');
		return new RegExp(`^${text}$`, /^INBOX/i.test(text) ? 'i' : '');
	});
	return (name) => all.some((p) => p.test(name));
}

function status(f: Folder, items: string[]): string {
	const values: Record<string, number> = {
		MESSAGES: f.messages.length,
		RECENT: 0,
		UIDNEXT: f.next,
		UIDVALIDITY: f.validity,
		UNSEEN: f.messages.filter((m) => !m.has('\\Seen')).length,
		SIZE: f.messages.reduce((sum, m) => sum + m.raw.length, 0)
	};
	const unknown = items.find((i) => !(i in values));
	if (unknown) throw new Refusal('BAD', `Unknown status item ${unknown}`);
	return `* STATUS ${quote(f.name)} (${items.map((i) => `${i} ${values[i]}`).join(' ')})`;
}

const quote = (s: string) => `"${s.replace(/["\\]/g, '\\$&')}"`;
const literal = (s: string) => `{${s.length}}\r\n${s}`;

/** An nstring; bytes that a quoted string cannot hold go into a literal. */
function nstring(s: string | undefined): string {
	if (s === undefined) return 'NIL';
	return /[\0\r\n\x80-\xff]/.test(s) || s.length > 1000 ? literal(s) : quote(s);
}

// --- SEARCH ----------------------------------------------------------------

type Condition = (m: Message, seq: number) => boolean;

/** The day of an IMAP or a mail date, as a number; time and zone do not count. */
function day(date = ''): number {
	const m = /(\d{1,2})[- ]([a-z]{3})[a-z]*[- ](\d{4})/i.exec(date);
	return m ? Date.UTC(Number(m[3]), months.findIndex((n) => same(n, m[2]!)), Number(m[1])) : NaN;
}

/** Reads one search key. */
function condition(a: Args, view: Message[]): Condition {
	if (a.atList) {
		const all = a.list(() => condition(a, view));
		return (m, n) => all.every((c) => c(m, n));
	}
	const set = a.accept(numberSet);
	if (set) {
		const has = inSet(set[0], view.length);
		return (_, n) => has(n);
	}
	const key = a.expect(/[A-Z]+/iy).toUpperCase();
	const text = () => Buffer.from(a.next(), 'latin1').toString().toLowerCase();
	const header = (name: string, value: string): Condition => {
		return (m) => m.root.fields.some((f) => f.name === name && readable(f.value).toLowerCase().includes(value));
	};
	const next = () => {
		a.space();
		return condition(a, view);
	};
	const flag = /^(UN)?(ANSWERED|DELETED|DRAFT|FLAGGED|SEEN)$/.exec(key);
	if (flag) return (m) => m.has('\\' + flag[2]) === !flag[1];
	if (/^(BCC|CC|FROM|SUBJECT|TO)$/.test(key)) return header(key.toLowerCase(), text());
	const when = /^(SENT)?(BEFORE|ON|SINCE)$/.exec(key);
	if (when) {
		const wanted = day(a.expect(/ (?:"\d{1,2}-[a-z]{3}-\d{4}"|\d{1,2}-[a-z]{3}-\d{4})/iy));
		const of = (m: Message) => day(when[1] ? get(m.root, 'date') : m.date);
		if (when[2] === 'BEFORE') return (m) => of(m) < wanted;
		return when[2] === 'ON' ? (m) => of(m) === wanted : (m) => of(m) >= wanted;
	}
	switch (key) {
		case 'ALL':
		case 'OLD':
			return () => true;
		case 'RECENT':
		case 'NEW':
			return () => false; // no message is ever \Recent
		case 'KEYWORD':
		case 'UNKEYWORD': {
			const keyword = a.next(atom);
			return (m) => m.has(keyword) === (key === 'KEYWORD');
		}
		case 'HEADER':
			return header(text(), text());
		case 'BODY':
		case 'TEXT': {
			const wanted = text();
			return (m) => ((key === 'TEXT' ? readable(m.root.header) : '') + bodies(m.root)).toLowerCase().includes(wanted);
		}
		case 'LARGER':
		case 'SMALLER': {
			const size = Number(a.expect(/ \d+/y));
			return (m) => (key === 'LARGER' ? m.raw.length > size : m.raw.length < size);
		}
		case 'NOT': {
			const not = next();
			return (m, n) => !not(m, n);
		}
		case 'OR': {
			const either = [next(), next()];
			return (m, n) => either.some((c) => c(m, n));
		}
		case 'UID': {
			a.space();
			const has = inSet(a.expect(numberSet), view.at(-1)?.uid ?? 0);
			return (m) => has(m.uid);
		}
		default:
			throw new Refusal('BAD', `Unknown search key ${key}`);
	}
}

/** Undoes a transfer encoding. */
function bytes(s: string, encoding: string): Buffer {
	if (/^b(ase64)?$/i.test(encoding)) return Buffer.from(s, 'base64');
	if (!/^q(uoted-printable)?$/i.test(encoding)) return Buffer.from(s, 'latin1');
	const plain = s.replace(/=[ \t]*\r?\n/g, '').replace(/=([0-9A-F]{2})/gi, (_, hex) => String.fromCharCode(parseInt(hex, 16)));
	return Buffer.from(plain, 'latin1');
}

/** Bytes as text; an unknown charset counts as UTF-8. */
function decode(data: Buffer, charset = 'utf-8'): string {
	try {
		return new TextDecoder(charset).decode(data);
	} catch {
		return data.toString();
	}
}

/** A header with its encoded words decoded (RFC 2047). */
function readable(header: string): string {
	return decode(Buffer.from(header, 'latin1')).replace(
		/=\?([^?*]+)(?:\*[^?]*)?\?([bq])\?([^?]*)\?=(?:\s+(?==\?))?/gi,
		(_, charset, encoding, text) => decode(bytes(/q/i.test(encoding) ? text.replace(/_/g, ' ') : text, encoding), charset)
	);
}

/** All text below a part, decoded, with the headers in between. */
function bodies(p: Part): string {
	const inside = p.parts ?? (p.message ? [p.message] : []);
	if (inside.length) return inside.map((c) => readable(c.header) + bodies(c)).join('\n');
	return same(p.type, 'text') ? decode(bytes(p.body, p.encoding), param(p.params, 'charset')) : '';
}

// --- MIME ------------------------------------------------------------------

interface Part {
	/** With the empty line that ends it. */
	header: string;
	fields: { name: string; raw: string; value: string }[];
	body: string;
	type: string;
	subtype: string;
	params: [string, string][];
	encoding: string;
	/** The parts of a multipart. */
	parts?: Part[];
	/** The message in a message/rfc822. */
	message?: Part;
}

const get = (p: Pick<Part, 'fields'>, name: string) => p.fields.find((f) => f.name === name)?.value || undefined;
const param = (params: [string, string][], name: string) => params.find(([k]) => same(k, name))?.[1];

function parse(raw: string, fallback = 'text/plain; charset=us-ascii'): Part {
	const end = /^\r?\n|\r?\n\r?\n/.exec(raw);
	const cut = end ? end.index + end[0].length : raw.length;
	const header = raw.slice(0, cut);
	const body = raw.slice(cut);
	const fields = [...header.matchAll(/^([^\s:]+)[ \t]*:(.*(?:\r?\n[ \t].*)*)/gm)].map(([all, name, value]) => ({
		name: name!.toLowerCase(),
		raw: all,
		value: value!.replace(/\r?\n(?=[ \t])/g, '').trim()
	}));
	const declared = get({ fields }, 'content-type') ?? '';
	const { value, params } = parameters(/^[^\s;/]+\/[^\s;/]+\s*(;|$)/.test(declared) ? declared : fallback);
	const [type, subtype] = value.split('/') as [string, string];
	const encoding = get({ fields }, 'content-transfer-encoding') ?? '7bit';
	const part: Part = { header, fields, body, type, subtype, params, encoding };
	if (same(type, 'multipart')) {
		const inner = same(subtype, 'digest') ? 'message/rfc822' : undefined;
		part.parts = split(body, param(params, 'boundary')).map((p) => parse(p, inner));
	} else if (same(value, 'message/rfc822')) {
		part.message = parse(body);
	}
	return part;
}

/** Cuts a multipart body; the line break before a boundary belongs to it. */
function split(body: string, boundary = ''): string[] {
	const line = new RegExp(`(?:^|\\r?\\n)--${escape(boundary)}(--)?[ \\t]*(?=\\r?\\n|$)`, 'g');
	const parts: string[] = [];
	let start = -1;
	for (const m of body.matchAll(line)) {
		if (start >= 0) parts.push(body.slice(start, m.index));
		start = m.index + m[0].length;
		start += /^\r?\n/.exec(body.slice(start, start + 2))?.[0].length ?? 0;
		if (m[1]) start = -1;
		if (m[1]) break;
	}
	if (start >= 0) parts.push(body.slice(start)); // cut off before its end
	return parts.length ? parts : [''];
}

/** A value with parameters, as in Content-Type; RFC 2231 ones stay as they are. */
function parameters(field: string): { value: string; params: [string, string][] } {
	const params = [...field.matchAll(/;\s*([^\s=;"]+)\s*=\s*(?:"((?:[^"\\]|\\.)*)"|([^\s;]*))/g)].map(
		([, key, quoted, plain]): [string, string] => [key!, quoted?.replace(/\\(.)/g, '$1') ?? plain!]
	);
	return { value: field.split(';', 1)[0]!.trim(), params };
}

// --- FETCH -----------------------------------------------------------------

interface Item {
	name: string;
	show: (m: Message) => string;
	/** Fetching it makes the message \Seen. */
	reads?: boolean;
}

const macros: Record<string, string> = {
	ALL: 'FLAGS INTERNALDATE RFC822.SIZE ENVELOPE',
	FAST: 'FLAGS INTERNALDATE RFC822.SIZE',
	FULL: 'FLAGS INTERNALDATE RFC822.SIZE ENVELOPE BODY'
};

const attributes: Record<string, (m: Message) => string> = {
	UID: (m) => String(m.uid),
	FLAGS: (m) => `(${m.flags.join(' ')})`,
	INTERNALDATE: (m) => quote(m.date),
	'RFC822.SIZE': (m) => String(m.raw.length),
	RFC822: (m) => literal(m.raw),
	'RFC822.HEADER': (m) => literal(m.root.header),
	'RFC822.TEXT': (m) => literal(m.root.body),
	ENVELOPE: (m) => envelope(m.root),
	BODY: (m) => structure(m.root, false),
	BODYSTRUCTURE: (m) => structure(m.root, true)
};

function fetchItem(a: Args): Item {
	const name = a.expect(/[A-Z0-9.]+/iy).toUpperCase();
	if (!/^BODY(\.PEEK)?$/.test(name) || !a.accept(/\[/y)) {
		const show = attributes[name];
		if (!show) throw new Refusal('BAD', `Unknown item ${name}`);
		return { name, show, reads: name === 'RFC822' || name === 'RFC822.TEXT' };
	}
	const numbers = a.accept(/[1-9]\d*(?:\.[1-9]\d*)*/y)?.[0] ?? '';
	const word = numbers ? /\.(?:HEADER(?:\.FIELDS(?:\.NOT)?)?|TEXT|MIME)/iy : /HEADER(?:\.FIELDS(?:\.NOT)?)?|TEXT/iy;
	const what = a.accept(word)?.[0].toUpperCase() ?? '';
	if (what.includes('FIELDS')) a.space();
	const fields = what.includes('FIELDS') ? a.list(() => a.string()) : [];
	a.expect(/\]/y);
	const partial = a.accept(/<(\d+)\.([1-9]\d*)>/y);
	const from = Number(partial?.[1] ?? 0);
	const path = numbers ? numbers.split('.').map(Number) : [];
	return {
		name: `BODY[${numbers}${what}${fields.length ? ` (${fields.join(' ')})` : ''}]${partial ? `<${from}>` : ''}`,
		reads: name === 'BODY',
		show: (m) => {
			const all = section(m, path, what.replace(/^\./, ''), fields);
			return all === undefined ? 'NIL' : literal(partial ? all.slice(from, from + Number(partial[2])) : all);
		}
	};
}

/** The bytes of BODY[section]; undefined if the message has no such part. */
function section(m: Message, path: number[], what: string, fields: string[]): string | undefined {
	const part = find(m.root, path);
	if (!what) return path.length ? part?.body : m.raw;
	if (what === 'MIME') return part?.header;
	// Behind a part number these mean the message inside that part.
	const message = path.length ? part?.message : part;
	if (!message || what === 'TEXT') return message?.body;
	if (what === 'HEADER') return message.header;
	const kept = message.fields.filter((f) => fields.some((name) => same(name, f.name)) !== what.endsWith('NOT'));
	return kept.map((f) => f.raw + '\r\n').join('') + '\r\n';
}

/** Part 1.2: a message without parts is its own part 1. */
function find(message: Part, path: number[]): Part | undefined {
	let part: Part | undefined = message;
	let container: Part | undefined = message;
	for (const n of path) {
		part = container?.parts ? container.parts[n - 1] : n === 1 ? container : undefined;
		container = part?.message ?? (part?.parts && part);
	}
	return part;
}

function envelope(p: Part): string {
	const from = get(p, 'from');
	const people = [from, get(p, 'sender') ?? from, get(p, 'reply-to') ?? from, get(p, 'to'), get(p, 'cc'), get(p, 'bcc')];
	const [date, subject, reply, id] = ['date', 'subject', 'in-reply-to', 'message-id'].map((name) => nstring(get(p, name)));
	return `(${[date, subject, ...people.map(addresses), reply, id].join(' ')})`;
}

/** The address structures of a header field, groups as RFC 3501 wants them. */
function addresses(field = ''): string {
	let out = '';
	let words = '';
	let angle: string | undefined;
	let comment: string | undefined;
	const plain = (s: string) => s.trim().replace(/"((?:[^"\\]|\\.)*)"/g, (_, q: string) => q.replace(/\\(.)/g, '$1'));
	const add = (name?: string, mailbox?: string, host?: string) => (out += `(${[name, undefined, mailbox, host].map(nstring).join(' ')})`);
	const finish = () => {
		const spec = (angle ?? words).replace(/^@[^:]*:/, '').trim(); // without a source route
		const at = spec.lastIndexOf('@');
		const name = angle === undefined ? comment : plain(words) || undefined;
		if (spec) add(name, plain(at < 0 ? spec : spec.slice(0, at)), at < 0 ? '' : spec.slice(at + 1));
		words = '';
		angle = comment = undefined;
	};
	for (const [token] of field.matchAll(/"(?:[^"\\]|\\.)*"|\((?:[^()\\]|\\.)*\)|<[^>]*>|[,:;]|\s+|[^\s"(<,:;]+|./g)) {
		if (token === ':') {
			add(undefined, plain(words));
			words = '';
		} else if (token === ',' || token === ';') {
			finish();
			if (token === ';') add();
		} else if (/^<.*>$/.test(token)) angle = token.slice(1, -1);
		else if (/^\(.*\)$/.test(token)) comment = token.slice(1, -1);
		else words += token;
	}
	finish();
	return out ? `(${out})` : 'NIL';
}

/** BODYSTRUCTURE, or BODY without the extension data. */
function structure(p: Part, extended: boolean): string {
	const list = (params: [string, string][]) => (params.length ? `(${params.flat().map(nstring).join(' ')})` : 'NIL');
	const lines = String(p.body.split('\n').length - 1);
	const out: string[] = [];
	if (p.parts) {
		out.push(p.parts.map((c) => structure(c, extended)).join(''), nstring(p.subtype));
		if (extended) out.push(list(p.params));
	} else {
		out.push(nstring(p.type), nstring(p.subtype), list(p.params), nstring(get(p, 'content-id')));
		out.push(nstring(get(p, 'content-description')), nstring(p.encoding), String(p.body.length));
		if (p.message) out.push(envelope(p.message), structure(p.message, extended), lines);
		else if (same(p.type, 'text')) out.push(lines);
		if (extended) out.push(nstring(get(p, 'content-md5')));
	}
	if (extended) {
		const disposition = get(p, 'content-disposition');
		const { value, params } = parameters(disposition ?? '');
		const languages = get(p, 'content-language')?.split(',').map((l) => nstring(l.trim()));
		out.push(disposition ? `(${nstring(value)} ${list(params)})` : 'NIL');
		out.push(languages ? `(${languages.join(' ')})` : 'NIL', nstring(get(p, 'content-location')));
	}
	return `(${out.join(' ')})`;
}
