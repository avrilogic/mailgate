package pg

import (
	"context"
	"errors"
	"time"
	"uuid"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"

	"mailgate/internal/account"
	"mailgate/internal/kernel"
)

func restoreInvitation(r Invitation) account.Invitation {
	i := account.Invitation{ID: r.ID, TokenHash: r.TokenHash, CreatedBy: r.CreatedBy, Email: r.Email, CreatedAt: r.CreatedAt, ExpiresAt: r.ExpiresAt}
	if r.UsedAt != nil {
		i.UsedAt = *r.UsedAt
	}
	if r.UsedBy != nil {
		i.UsedBy = *r.UsedBy
	}
	return i
}

func unique(err error) bool {
	pe := (*pgconn.PgError)(nil)
	return errors.As(err, &pe) && pe.Code == "23505"
}

// InsertInvitation adds an invitation.
func (s Store) InsertInvitation(ctx context.Context, i account.Invitation) error {
	return s.q.InsertInvitation(ctx, InsertInvitationParams{
		ID: i.ID, TokenHash: i.TokenHash, CreatedBy: i.CreatedBy, Email: i.Email, CreatedAt: i.CreatedAt, ExpiresAt: i.ExpiresAt,
	})
}

// ListInvitations returns every invitation, newest first.
func (s Store) ListInvitations(ctx context.Context) ([]account.Invitation, error) {
	rows, err := s.q.ListInvitations(ctx)
	list := make([]account.Invitation, len(rows))
	for i, r := range rows {
		list[i] = restoreInvitation(r)
	}
	return list, err
}

// DeleteInvitation removes an unused invitation.
func (s Store) DeleteInvitation(ctx context.Context, id uuid.UUID) error {
	n, err := s.q.DeleteInvitation(ctx, id)
	if err == nil && n == 0 {
		return kernel.Fail(kernel.NotFound, "there is no unused invitation with this id")
	}
	return err
}

// InvitationByToken finds an invitation by the hash of its token.
func (s Store) InvitationByToken(ctx context.Context, tokenHash []byte) (account.Invitation, error) {
	r, err := s.q.InvitationByToken(ctx, tokenHash)
	if errors.Is(err, pgx.ErrNoRows) {
		return account.Invitation{}, kernel.Fail(kernel.NotFound, "there is no such invitation")
	}
	return restoreInvitation(r), err
}

// Join adds an account, spends the invitation, links Google and starts the
// session, all or nothing.
func (s Store) Join(ctx context.Context, a account.Account, invitation uuid.UUID, google *account.Identity, v account.Session) error {
	return pgx.BeginFunc(ctx, s.db, func(tx pgx.Tx) error {
		q := s.q.WithTx(tx)
		err := q.InsertAccount(ctx, InsertAccountParams{
			ID: a.ID, Email: a.Email, Name: a.Name, PasswordHash: a.PasswordHash, IsAdmin: a.Admin, CreatedAt: a.CreatedAt,
		})
		if unique(err) {
			return kernel.Fail(kernel.Exists, "there is already an account for %s; sign in instead", a.Email)
		}
		if err != nil {
			return err
		}
		if invitation != uuid.Nil() {
			n, err := q.UseInvitation(ctx, UseInvitationParams{ID: invitation, UsedAt: &a.CreatedAt, UsedBy: &a.ID})
			if err != nil {
				return err
			}
			if n == 0 {
				return kernel.Fail(kernel.Conflict, "the invitation was used in the meantime")
			}
		}
		if google != nil {
			err := q.InsertGoogle(ctx, InsertGoogleParams{Subject: google.Subject, AccountID: a.ID, Email: google.Email, CreatedAt: a.CreatedAt})
			if unique(err) {
				return kernel.Fail(kernel.Exists, "this Google account is already linked to another account")
			}
			if err != nil {
				return err
			}
		}
		return q.InsertSession(ctx, InsertSessionParams(v))
	})
}

// ByGoogle finds the account linked to a Google subject.
func (s Store) ByGoogle(ctx context.Context, subject string) (account.Account, error) {
	return found(s.q.AccountByGoogle(ctx, subject))
}

// LinkGoogle links an identity to an account.
func (s Store) LinkGoogle(ctx context.Context, id uuid.UUID, g account.Identity, now time.Time) error {
	err := s.q.InsertGoogle(ctx, InsertGoogleParams{Subject: g.Subject, AccountID: id, Email: g.Email, CreatedAt: now})
	if unique(err) {
		return kernel.Fail(kernel.Exists, "a Google account is already linked; unlink it first, or this Google account belongs to somebody else")
	}
	return err
}

// UnlinkGoogle removes the link.
func (s Store) UnlinkGoogle(ctx context.Context, id uuid.UUID) error {
	return s.q.DeleteGoogle(ctx, id)
}

// GoogleOf returns the linked Google address.
func (s Store) GoogleOf(ctx context.Context, id uuid.UUID) (string, error) {
	email, err := s.q.GoogleOf(ctx, id)
	if errors.Is(err, pgx.ErrNoRows) {
		return "", kernel.Fail(kernel.NotFound, "no Google account is linked")
	}
	return email, err
}
