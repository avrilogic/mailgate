-- name: EnsureInstallation :exec
INSERT INTO installation (single, id, created_at) VALUES (true, $1, $2) ON CONFLICT (single) DO NOTHING;

-- name: GetInstallation :one
SELECT id FROM installation WHERE single;
