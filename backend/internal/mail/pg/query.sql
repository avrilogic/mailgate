-- name: InsertMailbox :exec
INSERT INTO mailboxes (id, account_id, version, name, address, username,
    imap_host, imap_port, imap_security, smtp_host, smtp_port, smtp_security,
    secret, send_level, allowlist, sent_copy, drafts_folder, sent_folder,
    checked_at, check_error, created_at, updated_at, daily_limit)
VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21, $22, $23);

-- name: GetMailbox :one
SELECT * FROM mailboxes WHERE id = $1 AND account_id = $2;

-- name: SaveMailbox :one
-- Nothing comes back if somebody changed the mailbox since it was read.
UPDATE mailboxes SET version = version + 1, name = @name, address = @address, username = @username,
    imap_host = @imap_host, imap_port = @imap_port, imap_security = @imap_security,
    smtp_host = @smtp_host, smtp_port = @smtp_port, smtp_security = @smtp_security,
    secret = @secret, send_level = @send_level, allowlist = @allowlist, sent_copy = @sent_copy,
    drafts_folder = @drafts_folder, sent_folder = @sent_folder,
    checked_at = @checked_at, check_error = @check_error, updated_at = @updated_at, daily_limit = @daily_limit
WHERE id = @id AND account_id = @account_id AND version = @version
RETURNING *;

-- name: DeleteMailbox :execrows
DELETE FROM mailboxes WHERE id = $1 AND account_id = $2 AND version = $3;

-- name: ListMailboxes :many
SELECT * FROM mailboxes WHERE account_id = $1 ORDER BY lower(name), id;

-- name: InsertDraft :exec
INSERT INTO drafts (id, mailbox_id, account_id, version, state, to_addresses, cc_addresses, bcc_addresses,
    subject, text, in_reply_to, refs, message_id, connection_id, decided_at, decision_note,
    copy_uid, copy_validity, copy_error, attempts, last_error, sending_since, sent_at, created_at, updated_at, attachments, html)
VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21, $22, $23, $24, $25, $26, $27);

-- name: GetDraft :one
SELECT * FROM drafts WHERE id = $1 AND account_id = $2;

-- name: SaveDraft :one
-- Nothing comes back if somebody changed the draft since it was read.
UPDATE drafts SET version = version + 1, state = @state, to_addresses = @to_addresses, cc_addresses = @cc_addresses,
    bcc_addresses = @bcc_addresses, subject = @subject, text = @text, decided_at = @decided_at,
    decision_note = @decision_note, copy_uid = @copy_uid, copy_validity = @copy_validity, copy_error = @copy_error,
    attempts = @attempts, last_error = @last_error, sending_since = @sending_since, sent_at = @sent_at,
    updated_at = @updated_at, attachments = @attachments, html = @html
WHERE id = @id AND account_id = @account_id AND version = @version
RETURNING *;

-- name: DeleteDraft :execrows
DELETE FROM drafts WHERE id = $1 AND account_id = $2 AND version = $3;

-- name: ListDrafts :many
-- Newest first. No mailbox means all, no states every state.
SELECT * FROM drafts
WHERE account_id = @account_id
    AND (sqlc.narg('mailbox_id')::uuid IS NULL OR mailbox_id = sqlc.narg('mailbox_id'))
    AND (cardinality(@states::text[]) = 0 OR state = ANY(@states::text[]))
    AND (sqlc.narg('before')::uuid IS NULL OR id < sqlc.narg('before'))
ORDER BY id DESC
LIMIT @page_size;

-- name: SentWithoutApproval :one
SELECT count(*) FROM drafts
WHERE account_id = $1 AND mailbox_id = $2 AND state = 'sent' AND sent_at >= $3
    AND decision_note IN ('allowlist', 'direct');

-- name: InsertDraftFile :exec
INSERT INTO draft_files (id, draft_id, account_id, data) VALUES ($1, $2, $3, $4);

-- name: DeleteDraftFile :exec
DELETE FROM draft_files WHERE id = $1 AND account_id = $2;

-- name: DraftFiles :many
SELECT id, data FROM draft_files WHERE draft_id = $1 AND account_id = $2;
