// Package pg stores audit entries in PostgreSQL.
package pg

import (
	"context"
	"time"
	"uuid"

	"github.com/jackc/pgx/v5/pgxpool"

	"mailgate/internal/audit"
	"mailgate/internal/kernel"
)

// Store implements audit.Store.
type Store struct{ q *Queries }

var _ audit.Store = Store{}

// NewStore returns a store on the pool.
func NewStore(db *pgxpool.Pool) Store { return Store{q: New(db)} }

func orNull(id uuid.UUID) *uuid.UUID {
	if id == uuid.Nil() {
		return nil
	}
	return &id
}

func orZero(id *uuid.UUID) uuid.UUID {
	if id == nil {
		return uuid.Nil()
	}
	return *id
}

// Insert adds an entry.
func (s Store) Insert(ctx context.Context, e audit.Entry) error {
	return s.q.InsertEntry(ctx, InsertEntryParams{
		ID: e.ID, AccountID: e.AccountID, At: e.At, ConnectionID: orNull(e.Connection),
		Action: e.Action, MailboxID: orNull(e.Mailbox), Object: e.Object, Outcome: e.Outcome, Detail: e.Detail,
	})
}

// List reads a page of the actor's entries, newest first.
func (s Store) List(ctx context.Context, actor kernel.Actor, f audit.Filter) ([]audit.Entry, error) {
	rows, err := s.q.ListEntries(ctx, ListEntriesParams{
		AccountID: actor.ID, ConnectionID: orNull(f.Connection), MailboxID: orNull(f.Mailbox),
		Before: orNull(f.Before), PageSize: int32(f.Limit),
	})
	if err != nil {
		return nil, err
	}
	list := make([]audit.Entry, len(rows))
	for i, r := range rows {
		list[i] = audit.Entry{
			ID: r.ID, AccountID: r.AccountID, At: r.At, Connection: orZero(r.ConnectionID),
			Action: r.Action, Mailbox: orZero(r.MailboxID), Object: r.Object, Outcome: r.Outcome, Detail: r.Detail,
		}
	}
	return list, nil
}

// Prune deletes entries older than before.
func (s Store) Prune(ctx context.Context, before time.Time) (int64, error) {
	return s.q.PruneEntries(ctx, before)
}
