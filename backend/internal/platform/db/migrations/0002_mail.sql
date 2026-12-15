CREATE TABLE mailboxes (
    id             uuid PRIMARY KEY,
    account_id     uuid NOT NULL REFERENCES accounts ON DELETE CASCADE,
    version        bigint NOT NULL,
    name           text NOT NULL,
    address        text NOT NULL,
    username       text NOT NULL,
    imap_host      text NOT NULL,
    imap_port      integer NOT NULL,
    imap_security  text NOT NULL CHECK (imap_security IN ('tls', 'starttls')),
    smtp_host      text NOT NULL,
    smtp_port      integer NOT NULL,
    smtp_security  text NOT NULL CHECK (smtp_security IN ('tls', 'starttls')),
    secret         bytea NOT NULL,
    send_level     text NOT NULL CHECK (send_level IN ('read', 'drafts', 'approve', 'allowlist')),
    allowlist      text[] NOT NULL,
    sent_copy      text NOT NULL CHECK (sent_copy IN ('append', 'server')),
    drafts_folder  text NOT NULL,
    sent_folder    text NOT NULL,
    checked_at     timestamptz,
    check_error    text NOT NULL,
    created_at     timestamptz NOT NULL,
    updated_at     timestamptz NOT NULL
);
CREATE INDEX mailboxes_account ON mailboxes (account_id, name);

-- Clients that registered themselves (RFC 7591).
CREATE TABLE oauth_clients (
    id            text PRIMARY KEY,
    name          text NOT NULL,
    redirect_uris text[] NOT NULL,
    secret_hash   bytea,
    auth_method   text NOT NULL CHECK (auth_method IN ('none', 'client_secret_post', 'client_secret_basic')),
    created_at    timestamptz NOT NULL
);

-- One person's grant to one client.
CREATE TABLE connections (
    id           uuid PRIMARY KEY,
    account_id   uuid NOT NULL REFERENCES accounts ON DELETE CASCADE,
    client_id    text NOT NULL REFERENCES oauth_clients ON DELETE CASCADE,
    version      bigint NOT NULL,
    name         text NOT NULL,
    mailbox_ids  uuid[] NOT NULL,
    created_at   timestamptz NOT NULL,
    last_used_at timestamptz,
    revoked_at   timestamptz
);
CREATE INDEX connections_account ON connections (account_id, id DESC);

-- An authorization that waits for the person's consent.
CREATE TABLE oauth_requests (
    id             uuid PRIMARY KEY,
    client_id      text NOT NULL REFERENCES oauth_clients ON DELETE CASCADE,
    redirect_uri   text NOT NULL,
    code_challenge text NOT NULL,
    state          text NOT NULL,
    resource       text NOT NULL,
    scope          text NOT NULL,
    expires_at     timestamptz NOT NULL
);

CREATE TABLE oauth_codes (
    hash           bytea PRIMARY KEY,
    connection_id  uuid NOT NULL REFERENCES connections ON DELETE CASCADE,
    client_id      text NOT NULL,
    redirect_uri   text NOT NULL,
    code_challenge text NOT NULL,
    resource       text NOT NULL,
    expires_at     timestamptz NOT NULL
);

CREATE TABLE oauth_tokens (
    hash          bytea PRIMARY KEY,
    connection_id uuid NOT NULL REFERENCES connections ON DELETE CASCADE,
    kind          text NOT NULL CHECK (kind IN ('access', 'refresh')),
    family        uuid NOT NULL,
    expires_at    timestamptz NOT NULL,
    used_at       timestamptz
);
CREATE INDEX oauth_tokens_family ON oauth_tokens (family);
CREATE INDEX oauth_tokens_connection ON oauth_tokens (connection_id);

CREATE TABLE audit_entries (
    id         uuid PRIMARY KEY,
    account_id uuid NOT NULL REFERENCES accounts ON DELETE CASCADE,
    at         timestamptz NOT NULL,
    connection_id uuid,
    action     text NOT NULL,
    mailbox_id uuid,
    object     text NOT NULL,
    outcome    text NOT NULL CHECK (outcome IN ('ok', 'refused', 'error')),
    detail     text NOT NULL
);
CREATE INDEX audit_entries_account ON audit_entries (account_id, id DESC);
