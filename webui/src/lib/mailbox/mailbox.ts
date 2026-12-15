import { Security, SendLevel, SentCopy, type MailboxSettings } from '#lib/gen/mailgate/v1/mailbox_pb.js';

/** What a send level means, in the words the person reads. */
export const levels: { value: SendLevel; label: string; text: string }[] = [
	{ value: SendLevel.READ, label: 'Read only', text: 'Agents read mail and write nothing.' },
	{ value: SendLevel.DRAFTS, label: 'Drafts', text: 'Agents write drafts; nothing is sent.' },
	{ value: SendLevel.APPROVE, label: 'Send after approval', text: 'Every send waits until you approve it here.' },
	{
		value: SendLevel.ALLOWLIST,
		label: 'Allowlist',
		text: 'Mail to the addresses below goes out directly; anything else waits for your approval.'
	},
	{ value: SendLevel.DIRECT, label: 'Send directly', text: 'Agents send without asking. Use the daily limit as an emergency brake.' }
];

export function level(v: SendLevel) {
	return levels.find((l) => l.value === v) ?? levels[2];
}

/** A form's state: plain strings and numbers that bind to fields. */
export type Form = {
	name: string;
	address: string;
	username: string;
	imapHost: string;
	imapPort: number;
	imapSecurity: Security;
	smtpHost: string;
	smtpPort: number;
	smtpSecurity: Security;
	level: SendLevel;
	allowlist: string;
	sentCopy: SentCopy;
	draftsFolder: string;
	sentFolder: string;
	dailyLimit: number;
	password: string;
};

export function emptyForm(): Form {
	return {
		name: '',
		address: '',
		username: '',
		imapHost: '',
		imapPort: 993,
		imapSecurity: Security.TLS,
		smtpHost: '',
		smtpPort: 587,
		smtpSecurity: Security.STARTTLS,
		level: SendLevel.APPROVE,
		allowlist: '',
		sentCopy: SentCopy.APPEND,
		draftsFolder: '',
		sentFolder: '',
		dailyLimit: 20,
		password: ''
	};
}

export function fromSettings(s: MailboxSettings | undefined): Form {
	const f = emptyForm();
	if (!s) return f;
	return {
		...f,
		name: s.name,
		address: s.address,
		username: s.username === s.address ? '' : s.username,
		imapHost: s.imap?.host ?? '',
		imapPort: s.imap?.port ?? 993,
		imapSecurity: s.imap?.security ?? Security.TLS,
		smtpHost: s.smtp?.host ?? '',
		smtpPort: s.smtp?.port ?? 587,
		smtpSecurity: s.smtp?.security ?? Security.STARTTLS,
		level: s.sendLevel,
		allowlist: s.allowlist.join('\n'),
		sentCopy: s.sentCopy,
		draftsFolder: s.draftsFolder,
		sentFolder: s.sentFolder,
		dailyLimit: s.dailyLimit
	};
}

export function toSettings(f: Form) {
	return {
		name: f.name,
		address: f.address,
		username: f.username,
		imap: { host: f.imapHost, port: Number(f.imapPort), security: f.imapSecurity },
		smtp: { host: f.smtpHost, port: Number(f.smtpPort), security: f.smtpSecurity },
		sendLevel: f.level,
		allowlist: f.allowlist
			.split(/[\s,;]+/)
			.map((s) => s.trim())
			.filter(Boolean),
		sentCopy: f.sentCopy,
		draftsFolder: f.draftsFolder,
		sentFolder: f.sentFolder,
		dailyLimit: Number(f.dailyLimit) || 0
	};
}

/** The usual port of a security choice, to switch along with it. */
export function usualPort(kind: 'imap' | 'smtp', s: Security): number {
	if (kind === 'imap') return s === Security.TLS ? 993 : 143;
	return s === Security.TLS ? 465 : 587;
}
