CREATE TABLE drafts (
    id             uuid PRIMARY KEY,
    mailbox_id     uuid NOT NULL REFERENCES mailboxes ON DELETE CASCADE,
    account_id     uuid NOT NULL REFERENCES accounts ON DELETE CASCADE,
    version        bigint NOT NULL,
    state          text NOT NULL CHECK (state IN ('draft', 'waiting', 'approved', 'sending', 'sent', 'rejected', 'failed')),
    to_addresses   text[] NOT NULL,
    cc_addresses   text[] NOT NULL,
    bcc_addresses  text[] NOT NULL,
    subject        text NOT NULL,
    text           text NOT NULL,
    in_reply_to    text NOT NULL,
    refs           text[] NOT NULL,
    message_id     text NOT NULL,
    connection_id  uuid,
    decided_at     timestamptz,
    decision_note  text NOT NULL,
    copy_uid       bigint NOT NULL,
    copy_validity  bigint NOT NULL,
    copy_error     text NOT NULL,
    attempts       integer NOT NULL,
    last_error     text NOT NULL,
    sending_since  timestamptz,
    sent_at        timestamptz,
    created_at     timestamptz NOT NULL,
    updated_at     timestamptz NOT NULL
);
-- The list: own drafts, waiting ones first in the app, newest first.
CREATE INDEX drafts_account ON drafts (account_id, id DESC);
CREATE INDEX drafts_waiting ON drafts (account_id) WHERE state = 'waiting';
