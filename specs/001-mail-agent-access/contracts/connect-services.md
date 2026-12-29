# Connect services (web app)

New files under `proto/mailgate/v1/`; the example `notice.proto` goes away.
All calls need a session; changes carry the version read.

- **MailboxService**: `SuggestSettings(address)` (FR-014), `TestMailbox`
  (settings + password, nothing saved), `CreateMailbox`, `GetMailbox`,
  `ListMailboxes`, `UpdateMailbox` (password optional: empty keeps it),
  `DeleteMailbox`.
- **DraftService**: `ListDrafts(state)`, `GetDraft`, `ApproveDraft(id,
  version)`, `RejectDraft(id, version, note)`, `RetryDraft`, `DeleteDraft`,
  `StopSharing(draft_id, attachment_id)` ([005](../../005-share-links/spec.md)).
  The web app shows waiting drafts first.
- **ConnectionService**: `ListConnections`, `UpdateConnection(name,
  mailbox_ids)`, `RevokeConnection`; `GetAuthorizationRequest(request_id)`
  for the consent page.
- **AuditService**: `ListAudit(filter, page)`.
- **PushService**: `GetVapidKey`, `Subscribe`, `Unsubscribe`.
- **AccountService** (exists) gains: `CreateInvitation`, `ListInvitations`,
  `RevokeInvitation` (admins), `SignUp(invitation, email, name, password)`,
  `LinkGoogle`/`UnlinkGoogle`. Google sign-in itself is plain HTTP
  (`/auth/google/start`, `/auth/google/callback`), because it is a redirect
  flow.
