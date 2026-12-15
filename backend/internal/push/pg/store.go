// Package pg stores push subscriptions in PostgreSQL.
package pg

import (
	"context"
	"uuid"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"

	"mailgate/internal/kernel"
	"mailgate/internal/push"
)

// Store implements push.Store.
type Store struct {
	db *pgxpool.Pool
	q  *Queries
}

var _ push.Store = Store{}

// NewStore returns a store on the pool.
func NewStore(db *pgxpool.Pool) Store { return Store{db: db, q: New(db)} }

// Save adds or replaces a subscription and keeps the newest max.
func (s Store) Save(ctx context.Context, v push.Subscription, max int) error {
	return pgx.BeginFunc(ctx, s.db, func(tx pgx.Tx) error {
		q := s.q.WithTx(tx)
		if err := q.UpsertSubscription(ctx, UpsertSubscriptionParams{
			ID: v.ID, AccountID: v.AccountID, Endpoint: v.Endpoint, P256dh: v.P256dh, Auth: v.Auth, UserAgent: v.UserAgent, CreatedAt: v.CreatedAt,
		}); err != nil {
			return err
		}
		return q.TrimSubscriptions(ctx, TrimSubscriptionsParams{AccountID: v.AccountID, Keep: int32(max)})
	})
}

// Delete forgets the actor's subscription of an endpoint.
func (s Store) Delete(ctx context.Context, actor kernel.Actor, endpoint string) error {
	return s.q.DeleteSubscription(ctx, DeleteSubscriptionParams{AccountID: actor.ID, Endpoint: endpoint})
}

// ForAccount returns the subscriptions of an account.
func (s Store) ForAccount(ctx context.Context, account uuid.UUID) ([]push.Subscription, error) {
	rows, err := s.q.SubscriptionsOf(ctx, account)
	list := make([]push.Subscription, len(rows))
	for i, r := range rows {
		list[i] = push.Subscription(r)
	}
	return list, err
}

// Gone deletes a subscription.
func (s Store) Gone(ctx context.Context, id uuid.UUID) error {
	return s.q.DeleteSubscriptionByID(ctx, id)
}
