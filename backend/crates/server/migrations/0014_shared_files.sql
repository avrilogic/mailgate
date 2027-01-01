-- Files too large for a mail: the mail has a link, the bytes lie in a folder
-- (MAILGATE_FILES_DIR). A file in the folder that no row names is deleted by
-- the service, so deleting a row is all it takes.
CREATE TABLE shared_files (
    -- The id of the attachment on the draft.
    id              uuid PRIMARY KEY,
    draft_id        uuid NOT NULL REFERENCES drafts ON DELETE CASCADE,
    account_id      uuid NOT NULL REFERENCES accounts ON DELETE CASCADE,
    version         bigint NOT NULL,
    token           text NOT NULL UNIQUE,
    file            uuid NOT NULL UNIQUE,
    name            text NOT NULL,
    content_type    text NOT NULL,
    size            bigint NOT NULL,
    sha256          text NOT NULL,
    keep_days       integer NOT NULL,
    keep_after_days integer NOT NULL,
    expires_at      timestamptz NOT NULL,
    served          bigint NOT NULL,
    downloads       integer NOT NULL,
    downloaded_at   timestamptz,
    ended_at        timestamptz
);
CREATE INDEX shared_files_draft ON shared_files (draft_id);

-- An upload for a link names its file in the folder and the room it takes.
ALTER TABLE uploads
    ADD COLUMN file uuid,
    ADD COLUMN reserved bigint NOT NULL DEFAULT 0;

ALTER TABLE platform_settings
    ADD COLUMN share_links boolean NOT NULL DEFAULT false,
    ADD COLUMN max_link_gb integer,
    ADD COLUMN keep_days integer,
    ADD COLUMN keep_after_days integer,
    ADD COLUMN space_gb integer;
