-- One row: the random id this installation gives itself towards the author's
-- outpost. It says nothing about who runs it.
CREATE TABLE installation (
    single     boolean PRIMARY KEY DEFAULT true CHECK (single),
    id         text NOT NULL,
    created_at timestamptz NOT NULL
);
