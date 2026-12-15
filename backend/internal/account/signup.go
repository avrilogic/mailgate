package account

import (
	"context"
	"strings"
	"uuid"

	"mailgate/internal/kernel"
)

// CreateInvitation makes an invitation and returns its token, shown once.
func (s *Service) CreateInvitation(ctx context.Context, actor kernel.Actor, email string) (Invitation, string, error) {
	token := s.Secrets.NewToken()
	i, err := NewInvitation(s.NewID(), actor, s.Secrets.HashToken(token), email, s.Now())
	if err != nil {
		return Invitation{}, "", err
	}
	return i, token, s.Store.InsertInvitation(ctx, i)
}

// Invitations lists every invitation to an admin.
func (s *Service) Invitations(ctx context.Context, actor kernel.Actor) ([]Invitation, error) {
	if err := adminOnly(actor); err != nil {
		return nil, err
	}
	return s.Store.ListInvitations(ctx)
}

// RevokeInvitation removes an unused invitation.
func (s *Service) RevokeInvitation(ctx context.Context, actor kernel.Actor, id uuid.UUID) error {
	if err := adminOnly(actor); err != nil {
		return err
	}
	return s.Store.DeleteInvitation(ctx, id)
}

func (s *Service) invitation(ctx context.Context, token string) (Invitation, error) {
	gone := kernel.Fail(kernel.NotFound, "this invitation link is not valid; ask for a new one")
	if token == "" {
		return Invitation{}, gone
	}
	i, err := s.Store.InvitationByToken(ctx, s.Secrets.HashToken(token))
	if kernel.Is(err, kernel.NotFound) {
		return Invitation{}, gone
	}
	return i, err
}

// CheckInvitation tells the sign-up page whether a link works, and for which
// address if it names one.
func (s *Service) CheckInvitation(ctx context.Context, token string) (string, error) {
	i, err := s.invitation(ctx, token)
	if err != nil {
		return "", err
	}
	if err := i.Use(i.Email, s.Now()); err != nil {
		return "", err
	}
	return i.Email, nil
}

// SignUp makes an account with an invitation (or without one when sign-up
// is open) and starts a session.
func (s *Service) SignUp(ctx context.Context, token, email, name, password string) (Account, string, error) {
	email, err := cleanEmail(email)
	if err != nil {
		return Account{}, "", err
	}
	if name, err = cleanName(name); err != nil {
		return Account{}, "", err
	}
	if err := checkNewPassword(password); err != nil {
		return Account{}, "", err
	}
	a := Account{ID: s.NewID(), Email: email, Name: name, PasswordHash: s.Secrets.HashPassword(password), CreatedAt: s.Now()}
	return s.join(ctx, token, a, nil)
}

func (s *Service) join(ctx context.Context, token string, a Account, google *Identity) (Account, string, error) {
	inv := uuid.Nil()
	if token != "" || !s.OpenSignUp {
		i, err := s.invitation(ctx, token)
		if err != nil {
			if token == "" {
				return Account{}, "", kernel.Fail(kernel.Forbidden, "signing up needs an invitation")
			}
			return Account{}, "", err
		}
		if err := i.Use(a.Email, s.Now()); err != nil {
			return Account{}, "", err
		}
		inv = i.ID
	}
	session, now := s.Secrets.NewToken(), s.Now()
	err := s.Store.Join(ctx, a, inv, google, Session{
		TokenHash: s.Secrets.HashToken(session), AccountID: a.ID, CreatedAt: now, ExpiresAt: now.Add(SessionLength),
	})
	if kernel.Is(err, kernel.Conflict) {
		return Account{}, "", kernel.Fail(kernel.Precondition, "this invitation was already used; ask for a new one")
	}
	return a, session, err
}

// SignInGoogle signs in with a verified Google identity. linkTo, when set,
// is the signed-in account that links it. Without a linked account a new one
// is made only with an invitation (or open sign-up). An account is never
// found by its e-mail address: a Google account takes over nothing it was
// not linked to.
func (s *Service) SignInGoogle(ctx context.Context, id Identity, invite string, linkTo *Account) (Account, string, error) {
	if id.Subject == "" {
		return Account{}, "", kernel.Fail(kernel.Unauthenticated, "Google did not confirm the sign-in")
	}
	if linkTo != nil {
		if err := s.Store.LinkGoogle(ctx, linkTo.ID, id, s.Now()); err != nil {
			return Account{}, "", err
		}
		return *linkTo, "", nil
	}
	a, err := s.Store.ByGoogle(ctx, id.Subject)
	if err == nil {
		token, err := s.startSession(ctx, a)
		return a, token, err
	}
	if !kernel.Is(err, kernel.NotFound) {
		return Account{}, "", err
	}
	if invite == "" && !s.OpenSignUp {
		return Account{}, "", kernel.Fail(kernel.Forbidden, "no account is linked to this Google login; sign in with your password and link it, or use an invitation")
	}
	email, err := cleanEmail(id.Email)
	if err != nil {
		return Account{}, "", err
	}
	name := strings.TrimSpace(id.Name)
	if name == "" {
		name, _, _ = strings.Cut(email, "@")
	}
	if name, err = cleanName(name); err != nil {
		return Account{}, "", err
	}
	return s.join(ctx, invite, Account{ID: s.NewID(), Email: email, Name: name, CreatedAt: s.Now()}, &id)
}

func (s *Service) startSession(ctx context.Context, a Account) (string, error) {
	token, now := s.Secrets.NewToken(), s.Now()
	return token, s.Store.StartSession(ctx, Session{
		TokenHash: s.Secrets.HashToken(token), AccountID: a.ID, CreatedAt: now, ExpiresAt: now.Add(SessionLength),
	})
}

// UnlinkGoogle removes the link; an account without a password keeps it.
func (s *Service) UnlinkGoogle(ctx context.Context, a Account) error {
	if a.PasswordHash == "" {
		return kernel.Fail(kernel.Precondition, "set a password first, or you cannot sign in any more")
	}
	return s.Store.UnlinkGoogle(ctx, a.ID)
}

// GoogleOf returns the linked Google address or "".
func (s *Service) GoogleOf(ctx context.Context, a Account) (string, error) {
	email, err := s.Store.GoogleOf(ctx, a.ID)
	if kernel.Is(err, kernel.NotFound) {
		return "", nil
	}
	return email, err
}
