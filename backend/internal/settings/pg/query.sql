-- name: GetSettings :one
SELECT version, max_attachment_mb, share_links, max_link_gb, keep_days, keep_after_days, space_gb, updated_at FROM platform_settings;

-- name: InsertSettings :execrows
INSERT INTO platform_settings (version, max_attachment_mb, share_links, max_link_gb, keep_days, keep_after_days, space_gb, updated_at)
VALUES (1, @max_attachment_mb, @share_links, @max_link_gb, @keep_days, @keep_after_days, @space_gb, @updated_at)
ON CONFLICT (only_row) DO NOTHING;

-- name: UpdateSettings :execrows
UPDATE platform_settings SET version = version + 1, max_attachment_mb = @max_attachment_mb, share_links = @share_links,
    max_link_gb = @max_link_gb, keep_days = @keep_days, keep_after_days = @keep_after_days, space_gb = @space_gb, updated_at = @updated_at
WHERE version = @version;
