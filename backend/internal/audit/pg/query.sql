-- name: InsertEntry :exec
INSERT INTO audit_entries (id, account_id, at, connection_id, action, mailbox_id, object, outcome, detail)
VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9);

-- name: ListEntries :many
-- Newest first, only the actor's own.
SELECT * FROM audit_entries
WHERE account_id = @account_id
    AND (sqlc.narg('connection_id')::uuid IS NULL OR connection_id = sqlc.narg('connection_id'))
    AND (sqlc.narg('mailbox_id')::uuid IS NULL OR mailbox_id = sqlc.narg('mailbox_id'))
    AND (sqlc.narg('before')::uuid IS NULL OR id < sqlc.narg('before'))
ORDER BY id DESC
LIMIT @page_size;

-- name: PruneEntries :execrows
DELETE FROM audit_entries WHERE at < $1;
