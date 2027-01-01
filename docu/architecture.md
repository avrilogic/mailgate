# Architecture

One binary serves the API of the web app, the OAuth endpoints, the MCP
endpoint, the probes and the web app, and talks to one PostgreSQL database
and to the users' mail servers. The rules behind this page are in the
constitution (`.specify/memory/constitution.md`).

```mermaid
flowchart LR
    B[Browser<br/>webui/] -- Connect, session cookie --> RPC
    A[Agent<br/>claude.ai, Claude Code] -- "MCP + bearer token" --> MCP
    A -- "OAuth: register, authorize, token" --> OW
    A -- "PUT /upload + one-time token" --> UP
    B -- "/upload#token" --> UP
    subgraph service[mailgate, one process]
        RPC[rpc adapters]
        MCP[mail/mcp, report/mcp]
        UP[mail/web]
        OW[oauth/web]
        subgraph core[Cores: no SQL, no HTTP, no protobuf]
            MAIL[mail<br/>Mailbox, Draft, Upload]
            OAUTH[oauth<br/>Client, Connection, Code, Token]
            ACC[account<br/>Account]
            AUD[audit]
            PUSH[push]
            REP[report]
        end
        PG[pg adapters]
        IMAP[mail/imap]
        SMTP[mail/smtp]
        AC[mail/autoconfig]
        WP[push/webpush]
        PGC[report/postgate]
    end
    DB[(PostgreSQL)]
    MS[Mail servers]
    PS[Push services]
    PGT[postgate]

    RPC --> MAIL & OAUTH & ACC & AUD & PUSH & REP
    MCP --> MAIL & REP
    UP --> MAIL
    OW --> OAUTH
    PG --> DB
    IMAP & SMTP --> MS
    WP --> PS
    PGC --> PGT
```

Arrows of use point inwards: adapters know their core, cores know nobody.
`server/src/lib.rs` is the only file that knows everything; it also adapts
one module to another's port (oauth asks mail whether mailboxes belong to a
person; oauth and push ask account whether a person is active; mail tells
push that a draft waits).

## Modules (Rust, `backend/crates`)

`core` holds the rules and the use cases, a folder per module; its
`Cargo.toml` names nothing that does input or output. `server` holds the
adapters under the same names and the service itself. `api` holds the types of
the contract.

| Module | Core | Adapters |
|---|---|---|
| `mail` | `Mailbox` (settings, send level, allowlist), `Draft` (states, compose), `Upload` (a file on its way to a draft), `SharedFile` (a file that goes out as a link), service | `pg`, `files` (a folder), `imap`, `smtp`, `autoconfig`, `rpc` (MailboxService, DraftService), `mcp` (tools), `web` (`/upload`, `/f/…`) |
| `oauth` | `Client`, `Request`, `Code`, `Token`, `Connection`, service | `pg`, `web` (HTTP endpoints, bearer check), `rpc` (ConnectionService) |
| `account` | `Account` (active or disabled), sessions, invitations, Google identities | `pg`, `rpc`, `google` (sign-in redirect flow) |
| `audit` | entries | `pg`, `rpc` |
| `push` | subscriptions | `pg`, `rpc`, `webpush` |
| `settings` | `Settings` (what an admin sets for the installation; the configuration gives the defaults) | `pg`; served by `AdminService` in `server/src/admin.rs` |
| `report` | reports of people and agents, answers | `pg`, `rpc`, `mcp` (`report_issue`), `postgate` (the operator's), `outpost` (the author's) |
| beside them in `server/src` | | `config`, `db`, `password`, `rpcx`, `seal` (AES-GCM), `netguard`, `mcpx`, `recheck`, `webui` |

Mailbox and draft are one module because a draft's rules need the mailbox's
send level, and a module never reaches into another
(`server/tests/architecture.rs`).

## Who is calling: the actor

Every store method over owned data takes a `kernel::Actor` and filters by
it; what belongs to someone else is "not found".

- A person in the web app: `Actor { id, admin }`.
- An agent: `Actor { id, connection, mailboxes }`, made from its access token.
  `may_use(mailbox)` keeps it inside the mailboxes the person granted; only
  a person approves, rejects, retries, adds mailboxes or changes
  connections.

## When access ends

| What happens | Ends |
|---|---|
| Sign out | this session |
| Change the password | every other session; with the choice in the form also every connection of an agent |
| Disconnect an agent | its connection and tokens |
| An admin disables an account | all sessions, tokens and codes, in one transaction; signing in is refused, push messages pause |

Two things keep the promise, and neither relies on the other. The rows are
deleted, and every check of a session or a token also asks whether the account
is active. A call that already runs, such as the live stream or a slow tool of
an agent, is checked again every two seconds and cut (`recheck.rs`);
only a mail that is already on its way out is sent to the end. Enabling an
account brings back mailboxes, drafts and grants, but no old session and no
old token.

Whatever is decided about an account is saved with the version it was read
with. So a sign-in that checked the old password a moment before it changed
leaves no session behind.

## Connecting an agent

```mermaid
sequenceDiagram
    participant C as Agent (claude.ai)
    participant M as mailgate
    participant P as Person (browser)
    C->>M: POST /mcp
    M-->>C: 401, resource_metadata=/.well-known/oauth-protected-resource/mcp
    C->>M: GET metadata, POST /oauth/register
    C->>P: open /oauth/authorize (PKCE S256)
    P->>M: sign in, consent page: choose mailboxes
    M-->>P: redirect to the client with code
    C->>M: POST /oauth/token (code + verifier)
    M-->>C: access (1 h) + refresh (30 d, rotating)
    C->>M: POST /mcp, Bearer
```

Tokens are random strings; the database keeps their SHA-256. A refresh
token that comes back after it was used revokes its whole family. Revoking a
connection deletes its tokens.

## A draft's way out

```mermaid
stateDiagram-v2
    [*] --> draft: create_draft
    draft --> draft: update_draft
    draft --> waiting: send_draft (level approve, or not all on the allowlist)
    draft --> approved: send_draft (allowlist covers all)
    waiting --> draft: update_draft
    waiting --> approved: owner approves
    waiting --> rejected: owner rejects (note)
    rejected --> draft: update_draft
    approved --> sending
    sending --> sent: SMTP accepted
    sending --> failed: refused or broken
    failed --> sending: owner retries
    failed --> draft: update_draft
    sent --> [*]
```

- Any change of the content takes the draft back to `draft`: the owner
  approves exactly the version that is sent, and approving carries the
  version the owner saw.
- Sending runs in three steps without an open transaction: save `sending`,
  talk to SMTP, save the result. A draft `sending` for more than five
  minutes is *stalled*; only the owner may send it again, because nobody
  knows whether it left.
- A message larger than the mail server takes (`SIZE` in its greeting) is not
  sent: before the owner is asked, `send_draft` refuses it; otherwise the draft
  is `failed` with both sizes.
- After sending, the same bytes go to the Sent folder (unless the server
  files them itself) and the copy leaves the Drafts folder.

## Files from disk

An agent does not write a file into a tool call; it sends it past the model.

```mermaid
sequenceDiagram
    participant A as Agent
    participant M as mailgate
    participant P as Person's browser
    A->>M: create_upload (name, size, sha256)
    M-->>A: upload_id, curl command, browser_url
    alt the agent has a shell
        A->>M: PUT /upload, token in X-Upload-Token
    else
        A->>P: browser_url (token after the #)
        P->>M: PUT /upload, token in X-Upload-Token
    end
    M-->>M: count, hash, store in pieces of 1 MB
    A->>M: add_attachment (draft, version, upload_id)
    M-->>A: draft with the sha256 of each attachment
```

- The token is worth one file of at most 15 MB (or what the admin set) within
  30 minutes; the
  database holds only its hash. It stands in a header or after the `#`, never
  in an address that a server or proxy logs.
- `Upload` goes open → receiving → stored → used. Of several transfers or
  drafts at the same moment, the version check lets one through. A failed
  transfer opens the ticket again; one that died with its container is taken
  over after 10 minutes without a sign of life.
- Attaching joins the pieces inside PostgreSQL, in the transaction that saves
  the draft. If the draft changed, both stay as they were.
- The files lie in the database, not on the container's disk, which does not
  outlive a deployment. What expired is deleted every five minutes.

## Larger files as a link

If the server has a folder for it (`MAILGATE_FILES_DIR`) and an admin switched
it on, the largest attachment is a threshold: a file over it goes into that
folder, and the mail gets a link. The way to the draft is the same as above,
so an agent learns nothing new.

```mermaid
sequenceDiagram
    participant A as Agent
    participant M as mailgate
    participant F as Folder
    participant R as Recipient
    A->>M: PUT /upload (over the threshold)
    M-->>M: reserve the space
    M->>F: one file, named by its id
    A->>M: add_attachment
    M-->>A: draft, the file marked link
    A->>M: send_draft
    M->>R: mail with link, size and last day
    R->>M: GET /f/token (page), then /download
    M-->>M: last byte sent: count it, 7 days left
```

- `SharedFile` knows how long it is there: a number of days from sending, and
  a shorter one from the first complete download. The mail names both. A draft
  that is written again starts the time again.
- The database is the truth. A file in the folder that no row names, or whose
  time is over, is deleted by the same clean-up as expired uploads.
- The space of all files is reserved before a transfer, under a lock, so two
  large ones cannot fill the disk together.
- Whoever has the link has the file: the token has 128 bits. The file is
  always served as a download of unknown type in a sandbox, never shown as a
  page of mailgate's origin. Links of a disabled account do not work.

## Mail servers

One IMAP or SMTP connection per call, logged in with the app password, which
is sealed with AES-256-GCM (key from a file, the mailbox id bound in).
`netguard.rs` dials only allowed ports and refuses private addresses
unless the operator allows them. Messages are read part by part from the
body structure, so attachments are never downloaded; HTML becomes plain
text. Server settings for a new address come from the domain's autoconfig
file, Thunderbird's ISPDB or the MX's provider, like Thunderbird.

## Agents and untrusted text

Mail is written by outsiders. Every tool that returns mail content says so
in its description and marks the result `untrusted: true`. Whatever a mail
says, sending is decided by the mailbox's send level and the owner.

## Live updates

`LiveService.Watch` is a server stream per open tab while the page is in the
foreground. `live` is a hub in memory (one process, no broker); the
mail, oauth and audit modules tell it what changed, and pages read again on a
hint (`webui/src/lib/live.svelte.ts`). A hidden tab closes its stream; push
notifications cover that time. The stream answers with
`X-Accel-Buffering: no`, so nginx in front passes the messages on at once.

## The web app

`src/lib/api.ts` makes the clients; `src/routes/` holds the pages:
Mailboxes, Outbox (waiting drafts first), Agents (connections and how to
connect), Activity (audit), the consent page `/oauth/consent`, sign-up and
sign-in. Admins find Platform (the configuration, read-only), Accounts (add,
disable, enable), Attachments (the largest file, larger ones as a link) and Invitations under
Administration (`/admin`, in the user menu), never in the main navigation. `src/service-worker.ts` shows push notifications with
"Approve and send" and caches nothing.
