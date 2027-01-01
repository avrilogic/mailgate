-- What admins set for the whole installation, in one row. NULL: the
-- server's configuration counts.
CREATE TABLE platform_settings (
    only_row          boolean PRIMARY KEY DEFAULT true CHECK (only_row),
    version           bigint NOT NULL,
    max_attachment_mb integer,
    updated_at        timestamptz NOT NULL
);
