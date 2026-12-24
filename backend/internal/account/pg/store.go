// Package pg stores accounts and sessions in PostgreSQL. The SQL is in
// query.sql, sqlc writes the code that runs it (query.sql.go); this file
// translates between that and the core.
package pg

import (
	"context"
	"errors"
	"time"
	"uuid"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"
	"github.com/jackc/pgx/v5/pgxpool"

	"mailgate/internal/account"
	"mailgate/internal/kernel"
)

// Store implements account.Store.
type Store struct {
	db *pgxpool.Pool
	q  *Queries
}

var _ account.Store = Store{}

// NewStore returns a store on the pool.
func NewStore(db *pgxpool.Pool) Store { return Store{db: db, q: New(db)} }

func restore(r Account) account.Account {
	a := account.Account{
		ID: r.ID, Version: r.Version, Email: r.Email, Name: r.Name, PasswordHash: r.PasswordHash, Admin: r.IsAdmin, CreatedAt: r.CreatedAt,
	}
	if r.DisabledAt != nil {
		a.DisabledAt = *r.DisabledAt
	}
	return a
}

var errChanged = kernel.Fail(kernel.Conflict, "the account was changed in the meantime; try again")

// save writes what may change of an account, at the version it was read with.
func save(ctx context.Context, q *Queries, a account.Account) error {
	p := SaveAccountParams{ID: a.ID, Version: a.Version, PasswordHash: a.PasswordHash}
	if !a.DisabledAt.IsZero() {
		p.DisabledAt = &a.DisabledAt
	}
	n, err := q.SaveAccount(ctx, p)
	if err == nil && n == 0 {
		return errChanged
	}
	return err
}

func found(r Account, err error) (account.Account, error) {
	if errors.Is(err, pgx.ErrNoRows) {
		return account.Account{}, kernel.Fail(kernel.NotFound, "there is no such account")
	}
	return restore(r), err
}

// Insert adds an account.
func (s Store) Insert(ctx context.Context, a account.Account) error {
	err := s.q.InsertAccount(ctx, InsertAccountParams{
		ID: a.ID, Email: a.Email, Name: a.Name, PasswordHash: a.PasswordHash, IsAdmin: a.Admin, CreatedAt: a.CreatedAt,
	})
	if pe := (*pgconn.PgError)(nil); errors.As(err, &pe) && pe.Code == "23505" { // unique_violation
		return kernel.Fail(kernel.Exists, "there is already an account for %s", a.Email)
	}
	return err
}

// ByID finds an account.
func (s Store) ByID(ctx context.Context, id uuid.UUID) (account.Account, error) {
	return found(s.q.AccountByID(ctx, id))
}

// ByEmail finds an account by its (lower-case) e-mail address.
func (s Store) ByEmail(ctx context.Context, email string) (account.Account, error) {
	return found(s.q.AccountByEmail(ctx, email))
}

// BySession finds the account of a running session.
func (s Store) BySession(ctx context.Context, tokenHash []byte, now time.Time) (account.Account, error) {
	return found(s.q.AccountBySession(ctx, AccountBySessionParams{TokenHash: tokenHash, Now: now}))
}

// List returns every account by e-mail.
func (s Store) List(ctx context.Context) ([]account.Account, error) {
	rows, err := s.q.ListAccounts(ctx)
	list := make([]account.Account, len(rows))
	for i, r := range rows {
		list[i] = restore(r)
	}
	return list, err
}

// StartSession stores a session and forgets expired ones.
func (s Store) StartSession(ctx context.Context, v account.Session, version int64) error {
	return pgx.BeginFunc(ctx, s.db, func(tx pgx.Tx) error {
		q := s.q.WithTx(tx)
		// The account's row first, as everywhere: no two wait for each other.
		n, err := q.InsertSessionAt(ctx, InsertSessionAtParams{
			TokenHash: v.TokenHash, AccountID: v.AccountID, CreatedAt: v.CreatedAt, ExpiresAt: v.ExpiresAt, Version: version,
		})
		if err != nil {
			return err
		}
		if n == 0 {
			return errChanged
		}
		return q.DeleteExpiredSessions(ctx, v.CreatedAt)
	})
}

// EndSession forgets a session.
func (s Store) EndSession(ctx context.Context, tokenHash []byte) error {
	return s.q.DeleteSession(ctx, tokenHash)
}

// SavePassword stores an account and ends its other sessions.
func (s Store) SavePassword(ctx context.Context, a account.Account, keep []byte) error {
	return pgx.BeginFunc(ctx, s.db, func(tx pgx.Tx) error {
		q := s.q.WithTx(tx)
		if err := save(ctx, q, a); err != nil {
			return err
		}
		return q.DeleteOtherSessions(ctx, DeleteOtherSessionsParams{AccountID: a.ID, Keep: keep})
	})
}

// EndAccess stores an account and ends all access to it. The codes and
// tokens are the oauth module's rows; they go here because everything has to
// end in one transaction (specs/002-disable-accounts/plan.md).
func (s Store) EndAccess(ctx context.Context, a account.Account, admins int) error {
	return pgx.BeginFunc(ctx, s.db, func(tx pgx.Tx) error {
		q := s.q.WithTx(tx)
		active, err := q.LockActiveAdmins(ctx)
		if err != nil {
			return err
		}
		if len(active) != admins {
			return errChanged
		}
		if err := save(ctx, q, a); err != nil {
			return err
		}
		if _, err := q.LockConnections(ctx, a.ID); err != nil {
			return err
		}
		if err := q.DeleteAgentTokens(ctx, a.ID); err != nil {
			return err
		}
		if err := q.DeleteAgentCodes(ctx, a.ID); err != nil {
			return err
		}
		return q.DeleteSessions(ctx, a.ID)
	})
}
