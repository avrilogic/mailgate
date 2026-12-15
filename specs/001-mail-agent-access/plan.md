# Implementation Plan: Mail access for agents

**Branch**: `001-mail-agent-access` | **Date**: 2026-12-15 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `/specs/001-mail-agent-access/spec.md`

## Summary

Turn the starter into mailgate: users keep IMAP/SMTP mailboxes with sealed
app passwords; mailgate is its own OAuth authorization server so that
claude.ai and Claude Code connect to `/mcp` without a hand-made client;
MCP tools read mail and write drafts; sending is decided by the draft
aggregate and the mailbox's send level, with approval in the web app and by
Web Push; every agent action is audited. The example module `notice` is
replaced by `draft`, which has the same life (draft → approved → sending →
sent/failed, stalled sends decided by a person).

## Technical Context

**Language/Version**: Go 1.27.5; SvelteKit 3, Svelte 5 (web app)

**Primary Dependencies**: connect v2, pgx v5 (exist); new: MCP go-sdk v1.9.1,
go-imap/v2 beta.10, go-smtp v0.26.0, go-sasl, go-message v0.18.2,
x/net/html, go-oidc v3.22.0 + x/oauth2 v0.38.0 (story 6), webpush-go v1.4.0
(story 5). Reasons per dependency in [research.md](research.md).

**Storage**: PostgreSQL (exists); new migrations `0002_mail.sql`,
`0003_oauth.sql`, …

**Testing**: `go test` against real PostgreSQL, in-process IMAP
(`imapmemserver`) and SMTP servers on localhost; contract tests in
`webui/tests/api`; MCP + OAuth end to end with the go-sdk client.

**Target Platform**: Linux container on `public` (edgegate), public name
under `jeanavril.com` via horus.

**Project Type**: web service (one binary) with static web app.

**Performance Goals**: a tool call answers in under 3 s against mailcow for
folders up to 50 000 messages (search runs on the server).

**Constraints**: every IMAP/SMTP/HTTP call has a time limit (IMAP 20 s,
SMTP 30 s, autoconfig 5 s); outgoing mail connections only to allowed ports;
no message bodies in logs or audit.

**Scale/Scope**: tens of users, a few mailboxes each.

## Constitution Check

| Principle | How the plan keeps it |
|---|---|
| I. Simple | One binary, one database. No queue: a send runs in the request that approves it (or in `send_draft` for the allowlist), with state `sending` surviving a crash. OAuth in-house instead of a second service. Opaque tokens, no JWT. |
| II. Core without technology | Modules `mail` (aggregates Mailbox and Draft), `oauth`, `audit`, `push`, `account`. Cores hold the rules (`Mailbox.SendDecision`, `Draft` transitions, code/token expiry and rotation in `oauth`). Ports: `Store`, `Vault` (sealing), `MailServer` (IMAP/SMTP, named after what `draft`/`mailbox` need), `Notifier` (push), `Discovery` (autoconfig). No network call inside a transaction: `send` = store `sending` → SMTP → store result. |
| III. Contract in `proto/` | Web app uses Connect only. MCP and OAuth are external protocols with fixed shapes → plain HTTP; recorded below. |
| IV. Nothing trusted | Sessions for all Connect calls; bearer token for `/mcp`; mailbox hosts restricted (ports, private ranges opt-in); no redirects; secrets from files; mail text marked untrusted; no-fill attributes on all mailbox fields (app password field is `new-password`-free no-fill too). |
| V. Real things | Real PostgreSQL, real IMAP/SMTP servers in-process, real OAuth client. |
| VI. Current | Versions looked up 2026-12-15; go-imap v2 is beta: `docu/versions.md` says why. |

Post-design re-check: passes, with the one deviation below.

## Project Structure

### Documentation (this feature)

```text
specs/001-mail-agent-access/
├── plan.md, research.md, data-model.md, quickstart.md
├── contracts/ (mcp-tools.md, oauth.md, connect-services.md)
└── tasks.md   (next: /speckit-tasks)
```

### Source Code

```text
proto/mailgate/v1/        account.proto (+invitations, Google), mailbox.proto,
                          draft.proto, connection.proto, audit.proto, push.proto
backend/internal/
├── account/              exists; + invitations, Google identity
├── mail/                 one module, two aggregates: Mailbox (send levels) and Draft (states);
│   │                     ports Store, Vault, MailServer, Discovery, Audit
│   ├── pg/  rpc/
│   ├── imap/             folders, search, fetch, append, delete; HTML→text
│   ├── smtp/             SMTP client, MIME building
│   ├── autoconfig/       Thunderbird-style discovery
│   └── mcp/              the MCP tools, registered on the server's MCP handler
├── oauth/                clients, connections, codes, tokens; pg/, rpc/ (connections), web/ (HTTP endpoints, bearer verifier)
├── audit/                use case + store; pg/, rpc/
├── push/                 subscriptions; pg/, rpc/, webpush/
├── platform/seal/        AES-GCM Vault
└── server/               wiring, /mcp handler with bearer check
webui/src/routes/         mailboxes/, drafts/ (waiting first), connections/,
                          audit/, oauth/consent/, signup/, settings/
```

`notice` and its webhook adapter are removed; its tests show the pattern the
draft follows.

**Structure Decision**: the template's single service with business modules.
Mailbox and draft share one module `mail`, because a draft's rules need the
mailbox's send level and the architecture test forbids one module reaching
into another. MCP tools are an adapter of `mail` like `rpc`; the actor
(account, connection, allowed mailboxes) travels in `kernel.Actor`. Audit is
its own module; `mail` sees it through its port `Audit`.

## Delivery order

1. **Slice A (stories 1, audit writes)**: seal, mailbox (+ test, autoconfig,
   IMAP read), oauth AS, MCP read tools, consent page, connections page.
   → Jean can read mail from Claude Code locally.
2. **Slice B (stories 2, 3)**: draft aggregate, Drafts folder sync, SMTP,
   approval page. → sending with approval.
3. **Slice C (stories 4, 5, 6)**: audit page, Web Push, invitations and
   Google sign-in.
4. Deployment on `public` (needs Jean's word: repo, DNS name, edgegate).

## Complexity Tracking

| Deviation | Why Needed | Simpler Alternative Rejected Because |
|---|---|---|
| Plain HTTP endpoints `/mcp`, `/oauth/*`, `/.well-known/*`, `/auth/google/*` beside Connect (principle III) | MCP and OAuth clients speak these fixed protocols; Connect cannot serve them | Proxying them through Connect is impossible; a second service breaks principle I |
| Cryptography (AES-GCM) outside the account module | App passwords must be recoverable to log in to IMAP, so they cannot be hashed | Storing them plain would expose every mailbox with one database dump |
