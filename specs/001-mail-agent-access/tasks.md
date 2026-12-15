# Tasks: Mail access for agents

**Input**: [plan.md](plan.md), [spec.md](spec.md), [data-model.md](data-model.md),
[contracts/](contracts/), [research.md](research.md)

Tests are required by principle V: every acceptance scenario gets one, against
real PostgreSQL and in-process IMAP/SMTP servers.

## Phase 1: Setup

- [x] T001 Add dependencies (go-sdk v1.9.1, go-imap/v2 beta.10, go-smtp v0.26.0, go-sasl, go-message v0.18.2, x/net) in backend/go.mod and note go-imap's beta in docu/versions.md
- [x] T002 Remove the example module: backend/internal/notice/, proto/mailgate/v1/notice.proto, webui/src/routes/notices/, its contract tests in webui/tests/api, and its wiring in backend/internal/server/server.go
- [x] T003 Add configuration `MAILGATE_PUBLIC_URL`, `MAILGATE_SECRET_KEY_FILE`, `MAILGATE_MAIL_PORTS`, `MAILGATE_MAIL_ALLOW_PRIVATE` in backend/internal/platform/config/config.go and docu/configuration.md

## Phase 2: Foundational

- [x] T004 [P] AES-256-GCM Vault with mailbox id as additional data in backend/internal/platform/seal/seal.go (+ test)
- [x] T005 [P] In-process IMAP (imapmemserver) and SMTP test servers in backend/internal/platform/mailtest/mailtest.go
- [x] T006 Migration 0002 with tables mailbox, oauth_client, connection, connection_mailbox, oauth_code, oauth_token, audit_entry per data-model.md in backend/internal/platform/db/migrations/0002_mail.sql
- [x] T007 Audit module (use case Record, store with actor filter) in backend/internal/audit/ and backend/internal/audit/pg/ (fields per data-model.md audit_entry)
- [x] T008 Dialer that allows only the configured ports and refuses private addresses unless allowed, in backend/internal/platform/netguard/netguard.go (+ test)

## Phase 3: User Story 1 — Connect a mailbox and let an agent read it (P1) 🎯 MVP

**Independent test**: user + mailbox on the test IMAP server; go-sdk OAuth client registers, authorizes with PKCE, reads folders and a message; a second user's mailbox is "not found".

- [x] T009 [US1] Mailbox aggregate with validation and send levels per data-model.md mailbox.name, mailbox.send_level, mailbox.allowlist, mailbox.imap_security in backend/internal/mail/mailbox.go (+ test of every rule)
- [x] T010 [US1] Ports Store, Vault, MailServer, Discovery in backend/internal/mail/ports.go
- [x] T011 [US1] Mailbox service: create (test login first), update (empty password keeps it), delete, list, get, test, suggest in backend/internal/mail/service.go
- [x] T012 [P] [US1] Store with actor filter in backend/internal/mail/pg/query.sql and store.go (+ test: other account → not found)
- [x] T013 [P] [US1] IMAP adapter: login, list folders with special use, search, fetch summary, fetch message with HTML→text and attachment list in backend/internal/mail/imap/ (+ tests against T005)
- [x] T014 [P] [US1] Autoconfig adapter (domain autoconfig, well-known, ISPDB, MX) in backend/internal/mail/autoconfig/ (+ test with local HTTPS server)
- [x] T015 [US1] mailbox.proto (MailboxService) and rpc handler in proto/mailgate/v1/mailbox.proto and backend/internal/mail/rpc/rpc.go
- [x] T016 [US1] OAuth core: client registration rules, code (60 s, once, PKCE S256), token issue/refresh rotation with family revocation, revocation in backend/internal/oauth/ (+ tests with fixed clock)
- [x] T017 [P] [US1] OAuth store in backend/internal/oauth/pg/
- [x] T018 [US1] OAuth HTTP endpoints and metadata per contracts/oauth.md in backend/internal/oauth/web/web.go
- [x] T019 [US1] connection.proto (ConnectionService incl. GetAuthorizationRequest) and rpc handler in backend/internal/oauth/rpc/rpc.go
- [x] T020 [US1] MCP server: bearer verifier, read tools list_mailboxes, list_folders, search_messages, get_message per contracts/mcp-tools.md, audit per call, untrusted wrapping in backend/internal/mail/mcp/
- [x] T021 [US1] Wiring of mailbox, oauth, mcp, audit and the cross-origin exception list in backend/internal/server/server.go
- [x] T022 [US1] End-to-end test with the go-sdk OAuth client against T005 in backend/internal/mail/mcp/e2e_test.go (scenarios 1.2–1.6)
- [x] T023 [P] [US1] Web app: mailboxes list and form (address → suggest, test, save; no-fill on every field) in webui/src/routes/mailboxes/
- [x] T024 [P] [US1] Web app: consent page in webui/src/routes/oauth/consent/ and connections page in webui/src/routes/connections/
- [ ] T025 [US1] Contract tests for MailboxService and ConnectionService in webui/tests/api/ (covered for now by backend/internal/server/agent_test.go, which drives both through Connect)

## Phase 4: User Story 2 — Draft a reply (P1)

**Independent test**: create_draft puts it in the Drafts folder with reply headers; update_draft replaces it; level read refuses.

- [x] T026 [US2] Draft aggregate with all states and transitions of data-model.md draft.state, draft.version, draft.approved_version in backend/internal/mail/draft.go (+ test: every action in every state, every level)
- [x] T027 [US2] Migration 0003 draft table in backend/internal/platform/db/migrations/0003_draft.sql and store in backend/internal/mail/pg/ (+ actor test)
- [x] T028 [US2] MIME building (one Message-ID per draft, In-Reply-To, References) in backend/internal/mail/smtp/mime.go (+ test)
- [x] T029 [US2] IMAP append/delete in Drafts folder in backend/internal/mail/imap/drafts.go
- [x] T030 [US2] Draft service create/update/delete/get/list with Drafts folder sync outside transactions in backend/internal/mail/service.go
- [x] T031 [US2] MCP tools create_draft, update_draft, get_draft, list_drafts, delete_draft in backend/internal/mail/mcp/drafts.go (+ tests 2.1–2.3)

## Phase 5: User Story 3 — Send with approval (P1)

**Independent test**: no SMTP message before approval, exactly one after, none after editing the approved draft; allowlist sends directly; crash leaves `sending`.

- [x] T032 [US3] SMTP adapter (STARTTLS/TLS, PLAIN) and Sent append in backend/internal/mail/smtp/smtp.go (+ test against T005)
- [x] T033 [US3] Send use cases request/approve/reject/retry with sending→sent/failed and stall rule in backend/internal/mail/service.go
- [x] T034 [US3] MCP tool send_draft in backend/internal/mail/mcp/drafts.go (+ tests 3.1, 3.4–3.7)
- [x] T035 [US3] draft.proto (DraftService) and rpc handler in backend/internal/mail/rpc/rpc.go
- [x] T036 [US3] Web app drafts page, waiting first, approve/reject with note, retry in webui/src/routes/drafts/
- [x] T037 [US3] Contract tests for DraftService (3.2, 3.3): backend/internal/server/send_test.go drives DraftService through Connect

## Phase 6: User Story 4 — Audit log (P2)

- [x] T038 [US4] audit.proto and rpc in backend/internal/audit/rpc/rpc.go; approvals and mailbox changes recorded
- [x] T039 [US4] Web app audit page in webui/src/routes/audit/ and contract test in webui/tests/api/

## Phase 7: User Story 5 — Approve from the phone (P2)

- [x] T040 [US5] Migration and push module with webpush adapter (webpush-go v1.4.0, VAPID key from file) in backend/internal/push/
- [x] T041 [US5] Notify on waiting; Approve action endpoint in backend/internal/mail/service.go and backend/internal/push/rpc/
- [x] T042 [US5] Service worker with notification actions and settings toggle in webui/src/service-worker.ts and webui/src/routes/settings/

## Phase 8: User Story 6 — Sign-up by invitation and with Google (P2)

- [x] T043 [US6] Invitations (data-model.md invitation.expires_at, invitation.used_at) and SignUp in backend/internal/account/ and account.proto
- [x] T044 [US6] Google sign-in (go-oidc v3.22.0, x/oauth2) with link/unlink, data-model.md google_identity.subject in backend/internal/account/google/
- [x] T045 [US6] Web app sign-up and Google buttons in webui/src/routes/signup/ and webui/src/routes/login/

## Phase 9: Polish

- [x] T046 docu/architecture.md and README.md describe mailgate instead of the starter
- [x] T047 docu/deployment.md: container on public, edgegate, public name, secrets as files
- [ ] T048 Run all checks of CLAUDE.md and quickstart.md by hand with mailcow

## Dependencies

Setup → Foundational → US1 → US2 → US3; US4 after T007 and US3; US5 after US3;
US6 after Foundational. Inside US1, T012–T014 and T017 run in parallel, T023
and T024 in parallel once T015/T019 exist.

## Strategy

MVP = US1 (read mail from Claude). Then US2+US3 together (drafts and sending
with approval), then US4–US6. Deployment only on Jean's word.
