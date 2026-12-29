// Package pg stores the settings of the installation in PostgreSQL.
package pg

import (
	"context"
	"errors"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"

	"mailgate/internal/kernel"
	"mailgate/internal/settings"
)

// Store implements settings.Store.
type Store struct{ q *Queries }

var _ settings.Store = Store{}

// NewStore returns a store on the pool.
func NewStore(db *pgxpool.Pool) Store { return Store{q: New(db)} }

// Get returns what is stored, or nothing.
func (s Store) Get(ctx context.Context) (settings.Data, error) {
	r, err := s.q.GetSettings(ctx)
	if errors.Is(err, pgx.ErrNoRows) {
		return settings.Data{}, nil
	}
	if err != nil {
		return settings.Data{}, err
	}
	return settings.Data{Version: r.Version, UpdatedAt: r.UpdatedAt, Chosen: settings.Values{
		MaxAttachmentMB: number(r.MaxAttachmentMb), ShareLinks: r.ShareLinks, MaxLinkGB: number(r.MaxLinkGb),
		KeepDays: number(r.KeepDays), KeepAfterDays: number(r.KeepAfterDays), SpaceGB: number(r.SpaceGb),
	}}, nil
}

// Save writes the settings if nobody was faster.
func (s Store) Save(ctx context.Context, d settings.Data) (settings.Data, error) {
	var n int64
	var err error
	c := d.Chosen
	p := InsertSettingsParams{
		MaxAttachmentMb: null(c.MaxAttachmentMB), ShareLinks: c.ShareLinks, MaxLinkGb: null(c.MaxLinkGB),
		KeepDays: null(c.KeepDays), KeepAfterDays: null(c.KeepAfterDays), SpaceGb: null(c.SpaceGB), UpdatedAt: d.UpdatedAt,
	}
	if d.Version == 0 {
		n, err = s.q.InsertSettings(ctx, p)
	} else {
		n, err = s.q.UpdateSettings(ctx, UpdateSettingsParams{
			Version: d.Version, MaxAttachmentMb: p.MaxAttachmentMb, ShareLinks: p.ShareLinks, MaxLinkGb: p.MaxLinkGb,
			KeepDays: p.KeepDays, KeepAfterDays: p.KeepAfterDays, SpaceGb: p.SpaceGb, UpdatedAt: p.UpdatedAt,
		})
	}
	if err != nil {
		return d, err
	}
	if n == 0 {
		return d, kernel.Fail(kernel.Conflict, "the settings were changed in the meantime; reload them")
	}
	d.Version++
	return d, nil
}

func number(p *int32) int {
	if p == nil {
		return 0
	}
	return int(*p)
}

func null(n int) *int32 {
	if n == 0 {
		return nil
	}
	v := int32(n)
	return &v
}
