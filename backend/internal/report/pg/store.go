// Package pg keeps the installation id.
package pg

import (
	"context"
	"time"

	"github.com/jackc/pgx/v5/pgxpool"
)

// Installation reads or makes the id once.
type Installation struct{ q *Queries }

// NewInstallation returns the store on the pool.
func NewInstallation(db *pgxpool.Pool) Installation { return Installation{q: New(db)} }

// ID returns the stored id, storing candidate first if there is none.
func (s Installation) ID(ctx context.Context, candidate string, now time.Time) (string, error) {
	if err := s.q.EnsureInstallation(ctx, EnsureInstallationParams{ID: candidate, CreatedAt: now}); err != nil {
		return "", err
	}
	return s.q.GetInstallation(ctx)
}
