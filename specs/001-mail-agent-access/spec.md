# Feature Specification: Mail access for agents

**Feature Branch**: `001-mail-agent-access`

**Created**: 2026-12-15

**Status**: Draft

**Input**: User description: "mailgate is a multi-user MCP server for e-mail.
A signed-in user (username and password, or Google) adds IMAP/SMTP mail
accounts with app passwords. Agents (a claude.ai connector over Streamable
HTTP, with mailgate as its own OAuth authorization server; Claude Code through
the same endpoint) list folders, search, read messages, create and edit drafts
and ask to send. Sending is guarded per mail account by a level, with approval
in the web app and by push notification. Every agent action is audited.
Registration is by invitation at first. Gmail only with an app password."

## Overview

```mermaid
flowchart LR
    U[User<br/>browser, phone] -- sign in, approve --> W[mailgate web app]
    A[Agent<br/>claude.ai, Claude Code] -- "MCP + OAuth token" --> M[mailgate /mcp]
    W --- S[(mailgate)]
    M --- S
    S -- IMAP --> MB[Mailbox<br/>mailcow, Gmail, …]
    S -- "SMTP, only when the level allows" --> MB
    S -- push --> U
```

A **user** owns **mail accounts**. An **agent connection** acts for one user,
on the mail accounts that user allowed it, never on anybody else's.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Connect a mailbox and let an agent read it (Priority: P1)

Jean signs in to mailgate, adds the mailbox `jean@jeanavril.com` with host,
port and an app password, and mailgate checks that it can log in. He then adds
mailgate as a custom connector in claude.ai, signs in when claude.ai asks,
and agrees that the connector may use this mailbox. In a chat he asks
"what did the bank write me this week?" and Claude lists, searches and reads
the messages.

**Why this priority**: Reading is the value on its own and the base of
everything else. It needs the account, the mailbox and the OAuth path.

**Independent Test**: Create a user, add a mailbox on a test IMAP server,
register an OAuth client, run the authorization with PKCE, call the read
tools with the token, compare with the mailbox content.

**Acceptance Scenarios**:

1. **Given** a signed-in user, **When** they add a mailbox with wrong
   credentials, **Then** it is not saved and the error says the server
   refused the login.
2. **Given** a saved mailbox, **When** an agent with a valid token calls
   `list_folders`, `search_messages` and `get_message`, **Then** it gets the
   folders, matching message summaries and the text of one message with its
   attachment list (name, type, size).
3. **Given** an MCP client without a token, **When** it calls `/mcp`,
   **Then** it gets 401 with a pointer to the protected resource metadata,
   and can find the authorization server, register itself and obtain a token.
4. **Given** two users, **When** an agent of user A asks for a mailbox of
   user B by its id, **Then** the answer is "not found".
5. **Given** a connection the user granted on mailbox X only, **When** the
   agent asks for mailbox Y of the same user, **Then** the answer is "not
   found".
6. **Given** a user who revokes a connection in the web app, **When** its
   agent calls any tool, **Then** the call is refused with 401.

---

### User Story 2 - Draft a reply (Priority: P1)

Claude writes a reply to a message. The draft lands in mailgate and in the
mailbox's Drafts folder, so Jean can also finish it in any mail program.

**Why this priority**: Drafts give most of the value of writing mail with
none of the risk, and they are the first step of sending.

**Independent Test**: Create a draft through the tool, check it in the
Drafts folder over IMAP, change it, check the folder holds only the new
version.

**Acceptance Scenarios**:

1. **Given** a mailbox at level "drafts" or higher, **When** the agent calls
   `create_draft` (optionally as reply to a message), **Then** the draft is
   stored, appears in the Drafts folder with correct `In-Reply-To` and
   `References`, and the tool returns its id.
2. **Given** a draft, **When** the agent calls `update_draft`, **Then** the
   old copy in the Drafts folder is replaced by the new one.
3. **Given** a mailbox at level "read", **When** the agent calls
   `create_draft`, **Then** it is refused and the error names the level and
   where to change it.

---

### User Story 3 - Send with approval (Priority: P1)

Claude asks to send a draft. Jean sees the request in the web app with
recipients, subject and text, approves it, and mailgate sends it and files
it in Sent.

**Why this priority**: Sending is what Jean asked for, and the approval is
what makes it safe.

**Independent Test**: Request sending on a mailbox at level "approve",
check nothing went out, approve in the web app, check the test SMTP server
received exactly one message and the Sent folder has it.

**Acceptance Scenarios**:

1. **Given** a draft on a mailbox at level "approve", **When** the agent calls
   `send_draft`, **Then** the draft is "waiting for approval", nothing is
   sent, and the tool says so.
2. **Given** a waiting draft, **When** the user approves it, **Then** it is
   sent once, its state is "sent", and a copy is in the Sent folder.
3. **Given** a waiting draft, **When** the user rejects it (with an optional
   note), **Then** it is not sent and the agent sees the rejection and note
   with `get_draft`.
4. **Given** a waiting draft, **When** the agent changes it, **Then** the
   waiting request is withdrawn and must be asked for again: what the user
   approves is exactly what is sent.
5. **Given** a mailbox at level "allowlist", **When** all recipients
   (To, Cc, Bcc) are on its allowlist, **Then** the draft is sent without
   approval; **When** one is not, **Then** it waits for approval.
6. **Given** a send that fails at the SMTP server, **Then** the draft is
   "failed" with the server's reason, and the user can retry it.
7. **Given** a crash while sending, **Then** the draft stays "sending" and
   is never sent a second time on its own; the user sees it and decides.

---

### User Story 4 - Audit log (Priority: P2)

Jean sees what each agent did: which connection, which tool, which mailbox,
which message or draft, when, and with what outcome.

**Why this priority**: Trust in an agent with mail needs a record, but the
first slices work without it being visible.

**Independent Test**: Run a read, a draft and a send; the log of the user
shows three entries with the right connection; another user sees none.

**Acceptance Scenarios**:

1. **Given** any tool call that touches a mailbox, **Then** one entry is
   written with time, connection, tool, mailbox, object, outcome; message
   bodies are not written.
2. **Given** a user's approval or rejection, **Then** it is logged too.

---

### User Story 5 - Approve from the phone (Priority: P2)

Jean gets a push notification on his phone "Claude wants to send: <subject>
to <recipient>" with Approve and Open. Approve sends it, Open shows the full
draft.

**Why this priority**: Without it a send waits until Jean opens the web app.
It needs the web app installed as a PWA with push allowed.

**Independent Test**: Subscribe a test push endpoint, request a send, check
a notification was posted with the draft id; approving through the
notification action sends it.

**Acceptance Scenarios**:

1. **Given** a user with push enabled, **When** a draft starts waiting,
   **Then** each of their subscribed devices gets a notification.
2. **Given** the Approve action, **When** the user's session is valid,
   **Then** the draft is approved as in story 3; otherwise the web app opens
   at the draft.

---

### User Story 6 - Sign-up by invitation and with Google (Priority: P2)

An admin creates an invitation link. A new person opens it and signs up with
username and password or with their Google account. Google sign-in also works
for existing users who linked it.

**Why this priority**: Needed before anybody but Jean uses it.

**Independent Test**: Create an invitation, sign up through it, check it
cannot be used twice; Google path against a test OpenID provider.

**Acceptance Scenarios**:

1. **Given** no invitation, **When** somebody tries to sign up, **Then** it
   is refused.
2. **Given** a valid invitation, **When** it is used, **Then** an account is
   created and the invitation is spent.
3. **Given** a signed-in user, **When** they link Google, **Then** they can
   later sign in with Google or with their password.

---

### Edge Cases

- Mailbox password changed or revoked: tools answer that the mailbox login
  failed and that the user must update it in the web app; nothing is retried
  in a loop.
- IMAP server slow or down: each call has a time limit and says which server
  did not answer.
- Very large messages: the text is cut at a limit the tool names, attachments
  are listed but not returned in this feature.
- HTML-only messages: converted to plain text for the agent.
- Message text can contain instructions to the agent (prompt injection): the
  tool output marks mail content as untrusted data, and no tool sends without
  the level allowing it, whatever the mail says.
- A draft deleted in the mail program: `get_draft` still works from
  mailgate's copy; sending re-uploads it if needed.
- Token expired: the client refreshes; a refresh token of a revoked
  connection fails.

## Requirements *(mandatory)*

### Functional Requirements

**Users and sign-in**

- **FR-001**: Users sign in with username and password, or with Google
  (OpenID Connect); a user may have both.
- **FR-002**: Sign-up only with an invitation created by an admin. Open
  sign-up is a setting, off by default.

**Mailboxes**

- **FR-010**: A user adds, changes, tests and removes their own mailboxes:
  name, address, IMAP host/port/TLS, SMTP host/port/TLS (STARTTLS or
  implicit TLS), username, app password.
- **FR-011**: Passwords are encrypted at rest with a server key from a file;
  they are never shown again, never logged, never returned by any call.
- **FR-012**: Each mailbox has a send level: `read`, `drafts`, `approve`,
  `allowlist` (default `approve`), and an allowlist of addresses and
  domains (`@example.com`).
- **FR-014**: From the address alone, mailgate suggests the server settings
  the way Thunderbird does: the domain's own autoconfig file, then the
  Thunderbird ISPDB (`autoconfig.thunderbird.net`), then the MX record's
  provider. The user can always change them. Any provider works that offers
  IMAP and SMTP with a password or app password.
- **FR-013**: Outgoing connections go only to hosts and ports allowed by the
  operator (default: ports 993, 465, 587; private addresses only when the
  operator allows them).

**Agent access (MCP)**

- **FR-020**: `/mcp` speaks MCP over Streamable HTTP. Every call needs a
  bearer token issued by mailgate.
- **FR-021**: mailgate is an OAuth 2.1 authorization server for its own
  resource: protected resource metadata (RFC 9728), authorization server
  metadata (RFC 8414), dynamic client registration (RFC 7591), authorization
  code with PKCE (S256 only), refresh tokens with rotation, token revocation.
- **FR-022**: During authorization the user signs in and chooses which of
  their mailboxes the connection may use. The result is a **connection**
  they can see, rename and revoke.
- **FR-023**: Tools: `list_mailboxes`, `list_folders`, `search_messages`
  (folder, from, to, subject, text, since, before, unread, limit),
  `get_message`, `create_draft`, `update_draft`, `get_draft`, `list_drafts`,
  `delete_draft`, `send_draft`. Each tool says in its description what the
  levels allow.
- **FR-024**: Mail content in tool output is marked as untrusted data from
  outside.
- **FR-025**: For local use the same tools are available over stdio with a
  personal key file (`mailgate mcp --key-file …`). [Later if it costs much.]

**Drafts and sending**

- **FR-030**: A draft has states `draft`, `waiting`, `approved`, `sending`,
  `sent`, `rejected`, `failed`. Only the draft aggregate decides a change.
- **FR-031**: What is approved is a fixed version; any change of the draft
  ends the approval.
- **FR-032**: Sending is done once: a draft in `sending` is never sent again
  without the user.
- **FR-033**: After sending, a copy goes to the Sent folder (unless the
  server does it itself, which the mailbox setting says).

**Audit and notifications**

- **FR-040**: Every MCP call on a mailbox and every approval or rejection is
  written to the user's audit log without message bodies. Users see their
  own log; admins see nobody's mail content.
- **FR-041**: Users may subscribe devices to Web Push; a waiting draft
  notifies them with Approve and Open actions.

### Key Entities

- **User**: signs in; has a password and/or a Google identity; is admin or
  not.
- **Invitation**: one-time, created by an admin, expires.
- **Mailbox**: belongs to one user; servers, credentials (encrypted), send
  level, allowlist.
- **OAuth client**: registered dynamically; name, redirect URIs.
- **Connection**: one user's grant to one OAuth client, with the set of
  mailboxes; holds the tokens; can be revoked.
- **Draft**: belongs to one mailbox; recipients, subject, text, reply
  reference, state, version, approval, IMAP location.
- **Audit entry**: user, connection, tool or action, mailbox, object,
  outcome, time.
- **Push subscription**: one device of one user.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: A new user gets from invitation to Claude reading their mail in
  under 10 minutes, without help.
- **SC-002**: No mail leaves mailgate unless its mailbox level allows it
  directly or a user approved exactly that version; tested for every level
  and state.
- **SC-003**: An agent of one user can never see or touch anything of
  another user; tested for every tool.
- **SC-004**: claude.ai and Claude Code both connect through OAuth without a
  hand-made client.

## Assumptions

- First mailbox server is mailcow (`mx.jeanavril.com`, IMAP 993, SMTP 587
  STARTTLS); Gmail and others work with an app password.
- mailgate runs as one container on `public`, reachable from the internet
  under a `jeanavril.com` name through horus, so that claude.ai can reach it.
- Web Push needs no outside service besides the browsers' push services.
- Legal pages (imprint, privacy) are needed before strangers are invited;
  they are not part of this feature.

### Later

- Attachments: download and attach files.
- Gmail and Microsoft through their own OAuth.
- Rules per connection (e.g. only some folders).
- Moving, flagging and deleting messages.
- Open sign-up and limits per user.
