-- Send level "direct" and a daily limit for sends without approval.
ALTER TABLE mailboxes DROP CONSTRAINT mailboxes_send_level_check;
ALTER TABLE mailboxes ADD CONSTRAINT mailboxes_send_level_check
    CHECK (send_level IN ('read', 'drafts', 'approve', 'allowlist', 'direct'));
ALTER TABLE mailboxes ADD COLUMN daily_limit integer NOT NULL DEFAULT 0;
CREATE INDEX drafts_sent ON drafts (mailbox_id, sent_at) WHERE state = 'sent';
