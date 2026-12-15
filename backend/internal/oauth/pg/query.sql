-- name: InsertClient :exec
INSERT INTO oauth_clients (id, name, redirect_uris, secret_hash, auth_method, created_at)
VALUES ($1, $2, $3, $4, $5, $6);

-- name: GetClient :one
SELECT * FROM oauth_clients WHERE id = $1;

-- name: InsertRequest :exec
INSERT INTO oauth_requests (id, client_id, redirect_uri, code_challenge, state, resource, scope, expires_at)
VALUES ($1, $2, $3, $4, $5, $6, $7, $8);

-- name: GetRequest :one
SELECT * FROM oauth_requests WHERE id = $1;

-- name: DeleteRequest :execrows
DELETE FROM oauth_requests WHERE id = $1;

-- name: DeleteExpiredRequests :exec
DELETE FROM oauth_requests WHERE expires_at < $1;

-- name: InsertConnection :exec
INSERT INTO connections (id, account_id, client_id, version, name, mailbox_ids, created_at, last_used_at, revoked_at)
VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9);

-- name: GetConnection :one
SELECT * FROM connections WHERE id = $1 AND account_id = $2;

-- name: ActiveConnection :one
SELECT * FROM connections
WHERE account_id = $1 AND client_id = $2 AND revoked_at IS NULL
ORDER BY id DESC LIMIT 1;

-- name: SaveConnection :one
-- Nothing comes back if somebody changed the connection since it was read.
UPDATE connections SET version = version + 1, name = @name, mailbox_ids = @mailbox_ids,
    last_used_at = @last_used_at, revoked_at = @revoked_at
WHERE id = @id AND account_id = @account_id AND version = @version
RETURNING *;

-- name: ListConnections :many
SELECT c.*, k.name AS client_name FROM connections c JOIN oauth_clients k ON k.id = c.client_id
WHERE c.account_id = $1
ORDER BY c.id DESC;

-- name: DeleteConnectionTokens :exec
DELETE FROM oauth_tokens WHERE connection_id = $1;

-- name: InsertCode :exec
INSERT INTO oauth_codes (hash, connection_id, client_id, redirect_uri, code_challenge, resource, expires_at)
VALUES ($1, $2, $3, $4, $5, $6, $7);

-- name: TakeCode :one
DELETE FROM oauth_codes WHERE hash = $1 RETURNING *;

-- name: GetToken :one
SELECT sqlc.embed(t), sqlc.embed(c) FROM oauth_tokens t JOIN connections c ON c.id = t.connection_id
WHERE t.hash = $1;

-- name: InsertToken :exec
INSERT INTO oauth_tokens (hash, connection_id, kind, family, expires_at, used_at)
VALUES ($1, $2, $3, $4, $5, NULL);

-- name: UseToken :execrows
UPDATE oauth_tokens SET used_at = $2 WHERE hash = $1 AND used_at IS NULL;

-- name: TouchConnection :exec
UPDATE connections SET last_used_at = $2 WHERE id = $1;

-- name: DeleteFamily :exec
DELETE FROM oauth_tokens WHERE family = $1;

-- name: DeleteToken :one
DELETE FROM oauth_tokens WHERE hash = $1 RETURNING kind, family;

-- name: DeleteExpiredTokens :exec
DELETE FROM oauth_tokens WHERE expires_at < $1;
