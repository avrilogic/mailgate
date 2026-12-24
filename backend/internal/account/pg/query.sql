-- name: InsertAccount :exec
INSERT INTO accounts (id, email, name, password_hash, is_admin, created_at)
VALUES ($1, $2, $3, $4, $5, $6);

-- name: AccountByEmail :one
SELECT * FROM accounts WHERE email = $1;

-- name: AccountBySession :one
SELECT a.* FROM accounts a JOIN sessions s ON s.account_id = a.id
WHERE s.token_hash = @token_hash AND s.expires_at > @now;

-- name: ListAccounts :many
SELECT * FROM accounts ORDER BY email;

-- name: DeleteExpiredSessions :exec
DELETE FROM sessions WHERE expires_at <= @now;

-- name: InsertSession :exec
INSERT INTO sessions (token_hash, account_id, created_at, expires_at) VALUES ($1, $2, $3, $4);

-- name: InsertSessionAt :execrows
-- Nothing is stored if somebody changed the account since it was read. The
-- lock makes such a change wait until the session is there to be ended.
INSERT INTO sessions (token_hash, account_id, created_at, expires_at)
SELECT @token_hash::bytea, a.id, @created_at::timestamptz, @expires_at::timestamptz
FROM accounts a WHERE a.id = @account_id AND a.version = @version FOR SHARE;

-- name: DeleteSession :exec
DELETE FROM sessions WHERE token_hash = $1;

-- name: AccountByID :one
SELECT * FROM accounts WHERE id = $1;

-- name: SaveAccount :execrows
-- Nothing changes if somebody changed the account since it was read.
UPDATE accounts SET version = version + 1, password_hash = @password_hash, disabled_at = @disabled_at
WHERE id = @id AND version = @version;

-- name: LockActiveAdmins :many
SELECT id FROM accounts WHERE is_admin AND disabled_at IS NULL ORDER BY id FOR NO KEY UPDATE;

-- name: LockConnections :many
-- Tokens being issued for them are stored first, so that they end too.
SELECT id FROM connections WHERE account_id = $1 ORDER BY id FOR UPDATE;

-- name: DeleteAgentTokens :exec
DELETE FROM oauth_tokens t USING connections c WHERE c.id = t.connection_id AND c.account_id = $1;

-- name: DeleteAgentCodes :exec
DELETE FROM oauth_codes k USING connections c WHERE c.id = k.connection_id AND c.account_id = $1;

-- name: DeleteSessions :exec
DELETE FROM sessions WHERE account_id = $1;

-- name: DeleteOtherSessions :exec
DELETE FROM sessions WHERE account_id = @account_id AND token_hash <> @keep;

-- name: InsertInvitation :exec
INSERT INTO invitations (id, token_hash, created_by, email, created_at, expires_at, used_at, used_by)
VALUES ($1, $2, $3, $4, $5, $6, NULL, NULL);

-- name: ListInvitations :many
SELECT * FROM invitations ORDER BY id DESC;

-- name: DeleteInvitation :execrows
DELETE FROM invitations WHERE id = $1 AND used_at IS NULL;

-- name: InvitationByToken :one
SELECT * FROM invitations WHERE token_hash = $1;

-- name: UseInvitation :execrows
-- Nothing changes if it was used in the meantime.
UPDATE invitations SET used_at = @used_at, used_by = @used_by WHERE id = @id AND used_at IS NULL;

-- name: AccountByGoogle :one
SELECT a.* FROM accounts a JOIN google_identities g ON g.account_id = a.id WHERE g.subject = $1;

-- name: InsertGoogle :exec
INSERT INTO google_identities (subject, account_id, email, created_at) VALUES ($1, $2, $3, $4);

-- name: DeleteGoogle :exec
DELETE FROM google_identities WHERE account_id = $1;

-- name: GoogleOf :one
SELECT email FROM google_identities WHERE account_id = $1;
