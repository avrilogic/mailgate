-- An account can be disabled. The version keeps a change that was decided on
-- an older state of the account from being saved.
ALTER TABLE accounts ADD COLUMN version bigint NOT NULL DEFAULT 1;
ALTER TABLE accounts ADD COLUMN disabled_at timestamptz;
