// Package pg stores the authorization server's data in PostgreSQL.
package pg

import (
	"context"
	"errors"
	"time"
	"uuid"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"

	"mailgate/internal/kernel"
	"mailgate/internal/oauth"
)

// Store implements oauth.Store.
type Store struct {
	db *pgxpool.Pool
	q  *Queries
}

var _ oauth.Store = Store{}

// NewStore returns a store on the pool.
func NewStore(db *pgxpool.Pool) Store { return Store{db: db, q: New(db)} }

func orNull(t time.Time) *time.Time {
	if t.IsZero() {
		return nil
	}
	return &t
}

func orZero(t *time.Time) time.Time {
	if t == nil {
		return time.Time{}
	}
	return *t
}

func notFound(what string) error { return kernel.Fail(kernel.NotFound, "there is no such %s", what) }

func restoreConnection(r Connection) *oauth.Connection {
	return oauth.RestoreConnection(connectionData(r))
}

func connectionData(r Connection) oauth.ConnectionData {
	return oauth.ConnectionData{
		ID: r.ID, AccountID: r.AccountID, ClientID: r.ClientID, Version: r.Version, Name: r.Name,
		Mailboxes: r.MailboxIDs, CreatedAt: r.CreatedAt, LastUsedAt: orZero(r.LastUsedAt), RevokedAt: orZero(r.RevokedAt),
	}
}

// InsertClient adds a client.
func (s Store) InsertClient(ctx context.Context, c oauth.Client) error {
	return s.q.InsertClient(ctx, InsertClientParams{
		ID: c.ID, Name: c.Name, RedirectURIs: c.RedirectURIs, SecretHash: c.SecretHash,
		AuthMethod: c.AuthMethod, CreatedAt: c.CreatedAt,
	})
}

// Client reads a client.
func (s Store) Client(ctx context.Context, id string) (oauth.Client, error) {
	r, err := s.q.GetClient(ctx, id)
	if errors.Is(err, pgx.ErrNoRows) {
		return oauth.Client{}, notFound("client")
	}
	if err != nil {
		return oauth.Client{}, err
	}
	return oauth.Client(r), nil
}

// InsertRequest adds a request and forgets expired ones.
func (s Store) InsertRequest(ctx context.Context, r oauth.Request) error {
	return pgx.BeginFunc(ctx, s.db, func(tx pgx.Tx) error {
		q := s.q.WithTx(tx)
		if err := q.DeleteExpiredRequests(ctx, r.ExpiresAt.Add(-oauth.RequestTTL)); err != nil {
			return err
		}
		return q.InsertRequest(ctx, InsertRequestParams(r))
	})
}

// Request reads a request.
func (s Store) Request(ctx context.Context, id uuid.UUID) (oauth.Request, error) {
	r, err := s.q.GetRequest(ctx, id)
	if errors.Is(err, pgx.ErrNoRows) {
		return oauth.Request{}, kernel.Fail(kernel.NotFound, "the request is gone; start connecting again in the application")
	}
	if err != nil {
		return oauth.Request{}, err
	}
	return oauth.Request(r), nil
}

// DeleteRequest removes a request.
func (s Store) DeleteRequest(ctx context.Context, id uuid.UUID) error {
	_, err := s.q.DeleteRequest(ctx, id)
	return err
}

// Grant ends the request, stores the connection and the code.
func (s Store) Grant(ctx context.Context, actor kernel.Actor, request uuid.UUID, c *oauth.Connection, isNew bool, code oauth.Code) error {
	d := c.Data()
	return pgx.BeginFunc(ctx, s.db, func(tx pgx.Tx) error {
		q := s.q.WithTx(tx)
		n, err := q.DeleteRequest(ctx, request)
		if err != nil {
			return err
		}
		if n == 0 {
			return kernel.Fail(kernel.NotFound, "the request was already answered")
		}
		if isNew {
			err = q.InsertConnection(ctx, InsertConnectionParams{
				ID: d.ID, AccountID: actor.ID, ClientID: d.ClientID, Version: d.Version, Name: d.Name,
				MailboxIDs: d.Mailboxes, CreatedAt: d.CreatedAt, LastUsedAt: orNull(d.LastUsedAt), RevokedAt: orNull(d.RevokedAt),
			})
		} else {
			_, err = q.SaveConnection(ctx, saveParams(actor, d))
			if errors.Is(err, pgx.ErrNoRows) {
				return kernel.Fail(kernel.Conflict, "the connection was changed in the meantime; try again")
			}
		}
		if err != nil {
			return err
		}
		return q.InsertCode(ctx, InsertCodeParams(code))
	})
}

func saveParams(actor kernel.Actor, d oauth.ConnectionData) SaveConnectionParams {
	return SaveConnectionParams{
		ID: d.ID, AccountID: actor.ID, Version: d.Version, Name: d.Name, MailboxIDs: d.Mailboxes,
		LastUsedAt: orNull(d.LastUsedAt), RevokedAt: orNull(d.RevokedAt),
	}
}

// ActiveConnection reads the actor's active connection to a client.
func (s Store) ActiveConnection(ctx context.Context, actor kernel.Actor, client string) (*oauth.Connection, error) {
	r, err := s.q.ActiveConnection(ctx, ActiveConnectionParams{AccountID: actor.ID, ClientID: client})
	if errors.Is(err, pgx.ErrNoRows) {
		return nil, notFound("connection")
	}
	if err != nil {
		return nil, err
	}
	return restoreConnection(r), nil
}

// Connection reads one of the actor's connections.
func (s Store) Connection(ctx context.Context, actor kernel.Actor, id uuid.UUID) (*oauth.Connection, error) {
	r, err := s.q.GetConnection(ctx, GetConnectionParams{ID: id, AccountID: actor.ID})
	if errors.Is(err, pgx.ErrNoRows) {
		return nil, notFound("connection")
	}
	if err != nil {
		return nil, err
	}
	return restoreConnection(r), nil
}

// SaveConnection writes a connection; a revoked one loses its tokens.
func (s Store) SaveConnection(ctx context.Context, actor kernel.Actor, c *oauth.Connection) (*oauth.Connection, error) {
	var saved Connection
	err := pgx.BeginFunc(ctx, s.db, func(tx pgx.Tx) (err error) {
		saved, err = writeConnection(ctx, s.q.WithTx(tx), actor, c.Data())
		return err
	})
	if err != nil {
		return nil, err
	}
	return restoreConnection(saved), nil
}

// SaveConnections writes several connections, all or none.
func (s Store) SaveConnections(ctx context.Context, actor kernel.Actor, list []*oauth.Connection) error {
	return pgx.BeginFunc(ctx, s.db, func(tx pgx.Tx) error {
		for _, c := range list {
			if _, err := writeConnection(ctx, s.q.WithTx(tx), actor, c.Data()); err != nil {
				return err
			}
		}
		return nil
	})
}

func writeConnection(ctx context.Context, q *Queries, actor kernel.Actor, d oauth.ConnectionData) (Connection, error) {
	saved, err := q.SaveConnection(ctx, saveParams(actor, d))
	if errors.Is(err, pgx.ErrNoRows) {
		return saved, kernel.Fail(kernel.Conflict, "the connection was changed in the meantime; reload it")
	}
	if err != nil || d.RevokedAt.IsZero() {
		return saved, err
	}
	return saved, q.DeleteConnectionTokens(ctx, d.ID)
}

// ListConnections reads the actor's connections, newest first.
func (s Store) ListConnections(ctx context.Context, actor kernel.Actor) ([]oauth.ConnectionRow, error) {
	rows, err := s.q.ListConnections(ctx, actor.ID)
	if err != nil {
		return nil, err
	}
	list := make([]oauth.ConnectionRow, len(rows))
	for i, r := range rows {
		list[i] = oauth.ConnectionRow{
			ConnectionData: connectionData(Connection{
				ID: r.ID, AccountID: r.AccountID, ClientID: r.ClientID, Version: r.Version, Name: r.Name,
				MailboxIDs: r.MailboxIDs, CreatedAt: r.CreatedAt, LastUsedAt: r.LastUsedAt, RevokedAt: r.RevokedAt,
			}),
			ClientName: r.ClientName,
		}
	}
	return list, nil
}

// TakeCode removes and returns a code.
func (s Store) TakeCode(ctx context.Context, hash []byte) (oauth.Code, error) {
	r, err := s.q.TakeCode(ctx, hash)
	if errors.Is(err, pgx.ErrNoRows) {
		return oauth.Code{}, notFound("code")
	}
	if err != nil {
		return oauth.Code{}, err
	}
	return oauth.Code(r), nil
}

// Token reads a token with its connection.
func (s Store) Token(ctx context.Context, hash []byte) (oauth.Token, *oauth.Connection, error) {
	r, err := s.q.GetToken(ctx, hash)
	if errors.Is(err, pgx.ErrNoRows) {
		return oauth.Token{}, nil, notFound("token")
	}
	if err != nil {
		return oauth.Token{}, nil, err
	}
	t := r.OauthToken
	return oauth.Token{
		Hash: t.Hash, ConnectionID: t.ConnectionID, Kind: oauth.Kind(t.Kind), Family: t.Family,
		ExpiresAt: t.ExpiresAt, UsedAt: orZero(t.UsedAt),
	}, restoreConnection(r.Connection), nil
}

// IssueTokens stores new tokens, marking the old refresh token used.
func (s Store) IssueTokens(ctx context.Context, old []byte, tokens []oauth.Token, connection uuid.UUID, now time.Time) error {
	return pgx.BeginFunc(ctx, s.db, func(tx pgx.Tx) error {
		q := s.q.WithTx(tx)
		// The connection's row first, as everywhere: whoever ends its tokens
		// waits for these, and no two wait for each other.
		if err := q.TouchConnection(ctx, TouchConnectionParams{ID: connection, LastUsedAt: &now}); err != nil {
			return err
		}
		if old != nil {
			n, err := q.UseToken(ctx, UseTokenParams{Hash: old, UsedAt: &now})
			if err != nil {
				return err
			}
			if n == 0 {
				return kernel.Fail(kernel.Conflict, "the refresh token was used in the meantime")
			}
		}
		if err := q.DeleteExpiredTokens(ctx, now); err != nil {
			return err
		}
		for _, t := range tokens {
			if err := q.InsertToken(ctx, InsertTokenParams{
				Hash: t.Hash, ConnectionID: t.ConnectionID, Kind: string(t.Kind), Family: t.Family, ExpiresAt: t.ExpiresAt,
			}); err != nil {
				return err
			}
		}
		return nil
	})
}

// RevokeFamily deletes every token of a family.
func (s Store) RevokeFamily(ctx context.Context, family uuid.UUID) error {
	return s.q.DeleteFamily(ctx, family)
}

// RevokeToken deletes a token; a refresh token takes its family along.
func (s Store) RevokeToken(ctx context.Context, hash []byte) error {
	return pgx.BeginFunc(ctx, s.db, func(tx pgx.Tx) error {
		q := s.q.WithTx(tx)
		r, err := q.DeleteToken(ctx, hash)
		if errors.Is(err, pgx.ErrNoRows) {
			return nil
		}
		if err != nil || r.Kind != string(oauth.Refresh) {
			return err
		}
		return q.DeleteFamily(ctx, r.Family)
	})
}
