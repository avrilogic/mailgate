CREATE TABLE invitations (
    id         uuid PRIMARY KEY,
    token_hash bytea NOT NULL UNIQUE,
    created_by uuid NOT NULL REFERENCES accounts ON DELETE CASCADE,
    email      text NOT NULL,
    created_at timestamptz NOT NULL,
    expires_at timestamptz NOT NULL,
    used_at    timestamptz,
    used_by    uuid REFERENCES accounts ON DELETE SET NULL
);

-- A Google account linked to a mailgate account, by Google's subject id.
CREATE TABLE google_identities (
    subject    text PRIMARY KEY,
    account_id uuid NOT NULL UNIQUE REFERENCES accounts ON DELETE CASCADE,
    email      text NOT NULL,
    created_at timestamptz NOT NULL
);
