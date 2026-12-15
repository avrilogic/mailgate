-- Files on drafts: the list (name, type, size) with the draft, the bytes
-- apart, so lists of drafts stay small.
ALTER TABLE drafts ADD COLUMN attachments jsonb NOT NULL DEFAULT '[]';
CREATE TABLE draft_files (
    id         uuid PRIMARY KEY,
    draft_id   uuid NOT NULL REFERENCES drafts ON DELETE CASCADE,
    account_id uuid NOT NULL REFERENCES accounts ON DELETE CASCADE,
    data       bytea NOT NULL
);
CREATE INDEX draft_files_draft ON draft_files (draft_id);
