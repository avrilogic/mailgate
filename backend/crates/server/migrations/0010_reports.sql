-- Reports people sent through "Report a problem", to follow them.
CREATE TABLE reports (
    id         uuid PRIMARY KEY,
    account_id uuid NOT NULL REFERENCES accounts ON DELETE CASCADE,
    target     text NOT NULL CHECK (target IN ('operator', 'author')),
    ticket_id  text NOT NULL,
    number     integer NOT NULL,
    title      text NOT NULL,
    status     text NOT NULL,
    issue_url  text NOT NULL,
    created_at timestamptz NOT NULL,
    updated_at timestamptz NOT NULL,
    UNIQUE (target, ticket_id)
);
CREATE INDEX reports_account ON reports (account_id, id DESC);

CREATE TABLE report_replies (
    report_id uuid NOT NULL REFERENCES reports ON DELETE CASCADE,
    at        timestamptz NOT NULL,
    text      text NOT NULL,
    author    text NOT NULL,
    digest    text NOT NULL,
    PRIMARY KEY (report_id, at, digest)
);

-- Where the operator's feed was read up to.
CREATE TABLE report_cursor (
    single boolean PRIMARY KEY DEFAULT true CHECK (single),
    cursor bigint NOT NULL
);
