-- name: GetSettings :one
SELECT version, max_attachment_mb, updated_at FROM platform_settings;

-- name: InsertSettings :execrows
INSERT INTO platform_settings (version, max_attachment_mb, updated_at) VALUES (1, $1, $2)
ON CONFLICT (only_row) DO NOTHING;

-- name: UpdateSettings :execrows
UPDATE platform_settings SET version = version + 1, max_attachment_mb = $2, updated_at = $3 WHERE version = $1;
