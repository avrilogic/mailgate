# Data model: Mail access for agents

All ids are UUIDv7. All times `timestamptz`. Every table that belongs to a
user carries `account_id`, and every store method filters by it
(principle II.5).

```mermaid
erDiagram
    account ||--o{ mailbox : owns
    account ||--o{ connection : grants
    account ||--o{ audit_entry : sees
    account ||--o{ push_subscription : has
    account ||--o| google_identity : "may link"
    oauth_client ||--o{ connection : "is granted"
    connection }o--o{ mailbox : "may use"
    connection ||--o{ oauth_token : holds
    mailbox ||--o{ draft : has
    invitation |o--o| account : "was used by"
```

## account (exists)

Extended by: `google_identity` (`account_id`, `subject` unique, `email`).
The e-mail stays the username for password sign-in.

## invitation

| Field | |
|---|---|
| id, token_hash | the link carries the token, the table its hash |
| created_by | admin account |
| expires_at, used_at, used_by | one use only |

## mailbox

| Field | Rule |
|---|---|
| id, account_id, version | |
| name | shown to the user and the agent, 1–60 characters |
| address | the From address |
| imap_host, imap_port, imap_security | `tls` or `starttls` |
| smtp_host, smtp_port, smtp_security | `tls` or `starttls` |
| username | usually the address |
| secret | sealed app password (Vault); never leaves the backend |
| send_level | `read`, `drafts`, `approve` (default), `allowlist` |
| allowlist | addresses and `@domain`s, lower case |
| sent_copy | `append` (default) or `server` (the server files Sent itself) |
| drafts_folder, sent_folder | found by special-use flags on first test, editable |
| checked_at, check_error | result of the last login test |

Rules in the aggregate `Mailbox`: `MayDraft()`, `SendDecision(recipients)
→ direct | needs approval | refused`.

## oauth_client

Registered by DCR. `id`, `name`, `redirect_uris`, `secret_hash` (empty for
public clients), `auth_method`, `created_at`, `last_used_at`. Clients
nobody connected for 30 days are forgotten.

## connection

One user's grant to one client: `id`, `account_id`, `client_id`, `name`
(defaults to the client's name), `mailbox_ids`, `created_at`,
`last_used_at`, `revoked_at`.

## oauth_code and oauth_token

- `oauth_code`: `hash`, `connection_id`, `redirect_uri`, `code_challenge`,
  `resource`, `expires_at` (60 s), used once.
- `oauth_token`: `hash`, `connection_id`, `kind` (`access` 1 h, `refresh`
  30 d), `family` (refresh rotation: reusing an old refresh token revokes the
  family), `expires_at`.

## draft

| Field | |
|---|---|
| id, mailbox_id, account_id, version | |
| to, cc, bcc | lists of addresses |
| subject, text | plain text body (HTML mail later) |
| in_reply_to, references | from the message answered |
| state | see below |
| approved_version | the version the user approved |
| decided_by, decided_at, decision_note | approval or rejection |
| imap_uid, imap_uidvalidity | its copy in the Drafts folder |
| message_id | fixed per draft, so a retry is recognisable |
| attempts, last_error, sent_at | |
| created_by_connection | which agent wrote it, empty if the user did |

```mermaid
stateDiagram-v2
    [*] --> draft: create
    draft --> draft: edit
    draft --> waiting: request send (level approve, or recipient not on allowlist)
    draft --> sending: request send (allowlist covers all)
    waiting --> draft: edit (approval request withdrawn)
    waiting --> approved: user approves
    waiting --> rejected: user rejects
    rejected --> draft: edit
    approved --> sending: start
    sending --> sent: SMTP accepted
    sending --> failed: SMTP refused
    failed --> sending: user retries
    failed --> draft: edit
    sent --> [*]
```

A draft in `sending` for longer than five minutes is **stalled**: only the
user can retry it (as in the template's notice). Level `read` refuses every
change; level `drafts` refuses `request send`.

## audit_entry

`id`, `account_id`, `at`, `actor` (`connection:<id>` or `user`), `action`
(tool name or `approve`/`reject`/`mailbox.update` …), `mailbox_id`,
`object` (message UID or draft id), `outcome` (`ok`, `refused`, `error`),
`detail` (short, never a body or a secret). Kept 365 days.

## push_subscription

`id`, `account_id`, `endpoint`, `p256dh`, `auth`, `user_agent`,
`created_at`. A 404/410 from the push service deletes it.
