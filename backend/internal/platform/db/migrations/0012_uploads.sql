-- Files on their way to a draft. Whoever holds the token may put one file
-- here over plain HTTP; add_attachment then moves it onto a draft. The
-- bytes lie in pieces, so receiving never holds a whole file in memory.
CREATE TABLE uploads (
    id              uuid PRIMARY KEY,
    account_id      uuid NOT NULL REFERENCES accounts ON DELETE CASCADE,
    connection_id   uuid,
    version         bigint NOT NULL,
    token_hash      bytea NOT NULL UNIQUE,
    name            text NOT NULL,
    content_type    text NOT NULL,
    want_size       bigint NOT NULL,
    want_sha256     text NOT NULL,
    size            bigint NOT NULL,
    sha256          text NOT NULL,
    state           text NOT NULL CHECK (state IN ('open', 'receiving', 'stored', 'used')),
    -- Counts the transfers; pieces of an earlier one never mix in.
    attempt         integer NOT NULL,
    receiving_since timestamptz,
    created_at      timestamptz NOT NULL,
    expires_at      timestamptz NOT NULL
);
CREATE INDEX uploads_account ON uploads (account_id);
CREATE INDEX uploads_expires ON uploads (expires_at);

CREATE TABLE upload_chunks (
    upload_id uuid NOT NULL REFERENCES uploads ON DELETE CASCADE,
    attempt   integer NOT NULL,
    n         integer NOT NULL,
    data      bytea NOT NULL,
    PRIMARY KEY (upload_id, attempt, n)
);
