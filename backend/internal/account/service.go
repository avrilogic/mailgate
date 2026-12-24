package account

import (
	"context"
	"strings"
	"uuid"

	"mailgate/internal/kernel"
)

// Service holds the use cases.
type Service struct {
	Store   Store
	Secrets Secrets
	Now     kernel.Clock
	NewID   kernel.IDs
	// OpenSignUp lets anybody sign up without an invitation.
	OpenSignUp bool
	// Connections ends agents' connections with a password change.
	Connections Connections

	throttle Throttle
	// decoy is checked for unknown e-mails, so they take as long as a wrong
	// password.
	decoy string
}

// New returns a ready service.
func New(store Store, secrets Secrets, now kernel.Clock, newID kernel.IDs) *Service {
	return &Service{Store: store, Secrets: secrets, Now: now, NewID: newID, decoy: secrets.HashPassword("decoy")}
}

// Create adds an account and returns its first password. The command line
// uses it for the first admin.
func (s *Service) Create(ctx context.Context, email, name string, admin bool) (Account, string, error) {
	email, err := cleanEmail(email)
	if err != nil {
		return Account{}, "", err
	}
	if name, err = cleanName(name); err != nil {
		return Account{}, "", err
	}
	password := s.Secrets.NewPassword()
	a := Account{
		ID: s.NewID(), Version: 1, Email: email, Name: name, PasswordHash: s.Secrets.HashPassword(password),
		Admin: admin, CreatedAt: s.Now(),
	}
	return a, password, s.Store.Insert(ctx, a)
}

// CreateBy is Create for a signed-in admin.
func (s *Service) CreateBy(ctx context.Context, actor kernel.Actor, email, name string, admin bool) (Account, string, error) {
	if err := adminOnly(actor); err != nil {
		return Account{}, "", err
	}
	return s.Create(ctx, email, name, admin)
}

// List returns every account to an admin.
func (s *Service) List(ctx context.Context, actor kernel.Actor) ([]Account, error) {
	if err := adminOnly(actor); err != nil {
		return nil, err
	}
	return s.Store.List(ctx)
}

// Active reports whether an account may be used. Other modules ask it before
// they act for a person who is not there: agents' calls, push messages.
func (s *Service) Active(ctx context.Context, id uuid.UUID) (bool, error) {
	a, err := s.Store.ByID(ctx, id)
	if kernel.Is(err, kernel.NotFound) {
		return false, nil
	}
	return err == nil && a.Active(), err
}

// Disable shuts an account out and ends all access to it.
func (s *Service) Disable(ctx context.Context, actor kernel.Actor, id uuid.UUID) (Account, error) {
	return s.change(ctx, actor, id, func(a *Account, admins int) error { return a.Disable(actor, admins, s.Now()) })
}

// Enable lets an account in again. It ends all access once more: what was
// being handed out at the moment of disabling was refused so far and must not
// come to life now.
func (s *Service) Enable(ctx context.Context, actor kernel.Actor, id uuid.UUID) (Account, error) {
	return s.change(ctx, actor, id, func(a *Account, _ int) error { return a.Enable(actor) })
}

func (s *Service) change(ctx context.Context, actor kernel.Actor, id uuid.UUID, decide func(a *Account, admins int) error) (Account, error) {
	list, err := s.List(ctx, actor)
	if err != nil {
		return Account{}, err
	}
	var found *Account
	admins := 0
	for i, a := range list {
		if a.Admin && a.Active() {
			admins++
		}
		if a.ID == id {
			found = &list[i]
		}
	}
	if found == nil {
		return Account{}, kernel.Fail(kernel.NotFound, "there is no such account")
	}
	if err := decide(found, admins); err != nil {
		return Account{}, err
	}
	return *found, s.Store.EndAccess(ctx, *found, admins)
}

// SignIn checks the password and starts a session. client is the caller's
// network address, for the throttle. The answer does not say whether the
// e-mail or the password was wrong; that an account is disabled is told only
// with the right password.
func (s *Service) SignIn(ctx context.Context, email, password, client string) (Account, string, error) {
	wrong := kernel.Fail(kernel.Unauthenticated, "e-mail or password is wrong")
	email = strings.ToLower(strings.TrimSpace(email))
	if len(email) > maxEmail {
		return Account{}, "", wrong // no account has it, and the throttle need not remember it
	}
	key := email + " " + client
	if s.throttle.Blocked(key, s.Now()) {
		return Account{}, "", kernel.Fail(kernel.Exhausted, "too many failed sign-ins; try again in a few minutes")
	}
	a, err := s.Store.ByEmail(ctx, email)
	if err != nil && !kernel.Is(err, kernel.NotFound) {
		return Account{}, "", err
	}
	hash := a.PasswordHash
	if err != nil {
		hash = s.decoy
	}
	if ok := s.Secrets.VerifyPassword(hash, password); !ok || err != nil {
		s.throttle.Failed(key, s.Now())
		return Account{}, "", wrong
	}
	s.throttle.Succeeded(key)
	token, err := s.startSession(ctx, a)
	return a, token, err
}

// startSession is the one way into an existing account.
func (s *Service) startSession(ctx context.Context, a Account) (string, error) {
	if !a.Active() {
		return "", ErrDisabled
	}
	token, now := s.Secrets.NewToken(), s.Now()
	return token, s.Store.StartSession(ctx, Session{
		TokenHash: s.Secrets.HashToken(token), AccountID: a.ID, CreatedAt: now, ExpiresAt: now.Add(SessionLength),
	}, a.Version)
}

// Authenticate returns the account of a session token.
func (s *Service) Authenticate(ctx context.Context, token string) (Account, error) {
	signIn := kernel.Fail(kernel.Unauthenticated, "please sign in")
	if token == "" {
		return Account{}, signIn
	}
	a, err := s.Store.BySession(ctx, s.Secrets.HashToken(token), s.Now())
	if kernel.Is(err, kernel.NotFound) || err == nil && !a.Active() {
		return Account{}, signIn
	}
	return a, err
}

// SignOut ends one session.
func (s *Service) SignOut(ctx context.Context, token string) error {
	return s.Store.EndSession(ctx, s.Secrets.HashToken(token))
}

// ChangePassword sets a new password and ends every other session. The
// connections of agents go on unless endConnections is set. They end first:
// if saving the password fails then, the person can try again with the
// password they know.
func (s *Service) ChangePassword(ctx context.Context, a Account, token, current, next string, endConnections bool) error {
	// An account made with Google has no password yet; it sets its first.
	if a.PasswordHash != "" && !s.Secrets.VerifyPassword(a.PasswordHash, current) {
		return kernel.Fail(kernel.Invalid, "the current password is wrong")
	}
	if err := checkNewPassword(next); err != nil {
		return err
	}
	if endConnections {
		if err := s.Connections.RevokeConnections(ctx, kernel.Actor{ID: a.ID, Admin: a.Admin}); err != nil {
			return err
		}
	}
	a.PasswordHash = s.Secrets.HashPassword(next)
	return s.Store.SavePassword(ctx, a, s.Secrets.HashToken(token))
}

func adminOnly(actor kernel.Actor) error {
	if !actor.Admin {
		return kernel.Fail(kernel.Forbidden, "only an admin can do this")
	}
	return nil
}
