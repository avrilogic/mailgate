-- name: EnsureInstallation :exec
INSERT INTO installation (single, id, created_at) VALUES (true, $1, $2) ON CONFLICT (single) DO NOTHING;

-- name: GetInstallation :one
SELECT id FROM installation WHERE single;

-- name: InsertReport :exec
INSERT INTO reports (id, account_id, target, ticket_id, number, title, status, issue_url, created_at, updated_at)
VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) ON CONFLICT (target, ticket_id) DO NOTHING;

-- name: ListReports :many
SELECT * FROM reports WHERE account_id = $1 ORDER BY id DESC LIMIT 200;

-- name: RepliesOf :many
SELECT r.report_id, r.at, r.text, r.author FROM report_replies r JOIN reports p ON p.id = r.report_id
WHERE p.account_id = $1 ORDER BY r.at;

-- name: OpenReports :many
SELECT * FROM reports WHERE target = $1 AND status NOT IN ('done', 'declined', 'deleted') ORDER BY id DESC LIMIT 1000;

-- name: ReportByTicket :one
SELECT * FROM reports WHERE target = $1 AND ticket_id = $2;

-- name: SetReportState :exec
UPDATE reports SET status = $2, issue_url = $3, updated_at = $4 WHERE id = $1;

-- name: InsertReply :execrows
INSERT INTO report_replies (report_id, at, text, author, digest) VALUES ($1, $2, $3, $4, md5($3)) ON CONFLICT DO NOTHING;

-- name: GetCursor :one
SELECT cursor FROM report_cursor WHERE single;

-- name: SaveCursor :exec
INSERT INTO report_cursor (single, cursor) VALUES (true, $1) ON CONFLICT (single) DO UPDATE SET cursor = EXCLUDED.cursor;
