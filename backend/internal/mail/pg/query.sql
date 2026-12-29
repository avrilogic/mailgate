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

-- name: LockAccount :exec
-- One at a time counts an account's uploads and adds one.
SELECT id FROM accounts WHERE id = $1 FOR NO KEY UPDATE;

-- name: CountUploads :one
SELECT count(*) FROM uploads WHERE account_id = $1 AND state <> 'used' AND expires_at > @now;

-- name: InsertUpload :exec
INSERT INTO uploads (id, account_id, connection_id, version, token_hash, name, content_type, want_size, want_sha256,
    size, sha256, state, attempt, file, reserved, receiving_since, created_at, expires_at)
VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18);

-- name: UploadByToken :one
-- The token of a disabled account opens nothing.
SELECT u.* FROM uploads u JOIN accounts a ON a.id = u.account_id AND a.disabled_at IS NULL
WHERE u.token_hash = $1;

-- name: GetUpload :one
SELECT * FROM uploads WHERE id = $1 AND account_id = $2;

-- name: SaveUpload :one
-- Nothing comes back if somebody changed the upload since it was read.
UPDATE uploads SET version = version + 1, name = @name, content_type = @content_type, size = @size, sha256 = @sha256,
    state = @state, attempt = @attempt, file = @file, reserved = @reserved, receiving_since = @receiving_since, expires_at = @expires_at
WHERE id = @id AND account_id = @account_id AND version = @version
RETURNING *;

-- name: InsertUploadChunk :execrows
-- Nothing is written once another transfer took over.
INSERT INTO upload_chunks (upload_id, attempt, n, data)
SELECT u.id, u.attempt, @n, @data FROM uploads u
WHERE u.id = @upload_id AND u.attempt = @attempt AND u.state = 'receiving';

-- name: DeleteUploadChunks :exec
-- Everything but the pieces of the attempt to keep; 0 keeps none.
DELETE FROM upload_chunks WHERE upload_id = @upload_id AND attempt <> @keep;

-- name: InsertDraftFileFromUpload :execrows
INSERT INTO draft_files (id, draft_id, account_id, data)
SELECT @id, @draft_id, @account_id, string_agg(c.data, ''::bytea ORDER BY c.n)
FROM upload_chunks c WHERE c.upload_id = @upload_id AND c.attempt = @attempt
HAVING count(*) > 0;

-- name: DeleteExpiredUploads :execrows
-- A transfer that still runs is left to finish.
DELETE FROM uploads WHERE expires_at <= @now AND (state <> 'receiving' OR receiving_since <= @stalled);

-- name: LockSpace :exec
-- One at a time takes room for a file, until its transaction ends.
SELECT pg_advisory_xact_lock(hashtextextended('mailgate.files', 0));

-- name: UsedSpace :one
-- What all files take, those on their way included, but not the upload
-- except.
SELECT ((SELECT coalesce(sum(u.reserved), 0) FROM uploads u WHERE u.file IS NOT NULL AND u.id <> @except_upload)
    + (SELECT coalesce(sum(f.size), 0) FROM shared_files f WHERE f.ended_at IS NULL AND f.expires_at > @now))::bigint;

-- name: NeededFiles :many
SELECT u.file::uuid AS file FROM uploads u WHERE u.file = ANY(@files::uuid[])
UNION ALL
SELECT f.file FROM shared_files f WHERE f.file = ANY(@files::uuid[]) AND f.ended_at IS NULL AND f.expires_at > @at;

-- name: InsertSharedFile :exec
INSERT INTO shared_files (id, draft_id, account_id, version, token, file, name, content_type, size, sha256,
    keep_days, keep_after_days, expires_at, served, downloads, downloaded_at, ended_at)
VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17);

-- name: SharedFileByToken :one
-- The links of a disabled account lead nowhere.
SELECT f.* FROM shared_files f JOIN accounts a ON a.id = f.account_id AND a.disabled_at IS NULL
WHERE f.token = $1;

-- name: SharedFilesOf :many
SELECT * FROM shared_files WHERE account_id = @account_id AND draft_id = ANY(@drafts::uuid[]);

-- name: SaveSharedFile :execrows
-- Nothing happens if somebody changed the file since it was read.
UPDATE shared_files SET version = version + 1, expires_at = @expires_at, served = @served, downloads = @downloads,
    downloaded_at = @downloaded_at, ended_at = @ended_at
WHERE id = @id AND account_id = @account_id AND version = @version;

-- name: DeleteSharedFile :exec
DELETE FROM shared_files WHERE id = $1 AND account_id = $2;
