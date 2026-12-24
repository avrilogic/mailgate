package oauth

import (
	"context"
	"errors"
	"net/url"
	"time"
	"uuid"

	"mailgate/internal/kernel"
)

// Service holds the use cases of the authorization server.
type Service struct {
	Store     Store
	Secrets   Secrets
	Accounts  Accounts
	Mailboxes Mailboxes
	// Resource is the MCP endpoint tokens are for, e.g.
	// https://mailgate.example.com/mcp.
	Resource string
	// Issuer is mailgate's public address.
	Issuer string
	Now    kernel.Clock
	NewID  kernel.IDs
	// Changed, if set, hears of every change of a connection.
	Changed func(account uuid.UUID, connection uuid.UUID)
}

func (s *Service) changed(account, connection uuid.UUID) {
	if s.Changed != nil {
		s.Changed(account, connection)
	}
}

// Register stores a new client. The secret is returned once and is empty
// for public clients.
func (s *Service) Register(ctx context.Context, r Registration) (Client, string, error) {
	var secret string
	var hash []byte
	if r.AuthMethod != AuthNone {
		secret = s.Secrets.NewToken()
		hash = s.Secrets.HashToken(secret)
	}
	c, err := NewClient(s.Secrets.NewToken(), r, hash, s.Now())
	if err != nil {
		return Client{}, "", err
	}
	if c.SecretHash == nil {
		secret = ""
	}
	return c, secret, s.Store.InsertClient(ctx, c)
}

// Client returns a registered client.
func (s *Service) Client(ctx context.Context, id string) (Client, error) {
	return s.Store.Client(ctx, id)
}

// Authorize starts an authorization. It returns the request to show on the
// consent page. An error without a redirect is shown to the person; an
// error with a redirect goes back to the client there.
func (s *Service) Authorize(ctx context.Context, p AuthorizeParams) (Request, string, error) {
	c, err := s.Store.Client(ctx, p.ClientID)
	if kernel.Is(err, kernel.NotFound) {
		return Request{}, "", kernel.Fail(kernel.Invalid, "the application is not registered here; connect it again")
	}
	if err != nil {
		return Request{}, "", err
	}
	redirect, err := ResolveRedirect(c, p)
	if err != nil {
		return Request{}, "", err
	}
	r, err := NewRequest(s.NewID(), c, redirect, p, s.Resource, s.Now())
	if err != nil {
		return Request{}, redirect, err
	}
	return r, redirect, s.Store.InsertRequest(ctx, r)
}

// Pending is a request on the consent page.
type Pending struct {
	Request Request
	Client  Client
	// Existing is the actor's active connection to the client, if any.
	Existing *Connection
}

// Pending returns a request that waits for the actor's consent.
func (s *Service) Pending(ctx context.Context, actor kernel.Actor, id uuid.UUID) (Pending, error) {
	if actor.Agent() {
		return Pending{}, kernel.Fail(kernel.Forbidden, "only a person can grant access")
	}
	r, err := s.Store.Request(ctx, id)
	if err != nil {
		return Pending{}, err
	}
	if r.Expired(s.Now()) {
		return Pending{}, kernel.Fail(kernel.NotFound, "the request has expired; start connecting again in the application")
	}
	c, err := s.Store.Client(ctx, r.ClientID)
	if err != nil {
		return Pending{}, err
	}
	p := Pending{Request: r, Client: c}
	if conn, err := s.Store.ActiveConnection(ctx, actor, c.ID); err == nil {
		p.Existing = conn
	} else if !kernel.Is(err, kernel.NotFound) {
		return Pending{}, err
	}
	return p, nil
}

// Decide answers a request and returns where to send the browser: back to
// the client with a code, or with access_denied.
func (s *Service) Decide(ctx context.Context, actor kernel.Actor, id uuid.UUID, allow bool, name string, mailboxes []uuid.UUID) (string, error) {
	p, err := s.Pending(ctx, actor, id)
	if err != nil {
		return "", err
	}
	if !allow {
		if err := s.Store.DeleteRequest(ctx, id); err != nil {
			return "", err
		}
		return s.redirect(p.Request, url.Values{"error": {"access_denied"}, "error_description": {"the person refused access"}}), nil
	}
	if err := s.Mailboxes.Owned(ctx, actor, mailboxes); err != nil {
		return "", err
	}
	now := s.Now()
	conn, isNew := p.Existing, p.Existing == nil
	if isNew {
		if conn, err = NewConnection(s.NewID(), actor.ID, p.Client, name, mailboxes, now); err != nil {
			return "", err
		}
	} else {
		if name != "" {
			if err := conn.Change(name, conn.d.Mailboxes); err != nil {
				return "", err
			}
		}
		if err := conn.Grant(mailboxes, now); err != nil {
			return "", err
		}
	}
	code := s.Secrets.NewToken()
	if err := s.Store.Grant(ctx, actor, id, conn, isNew, NewCode(s.Secrets.HashToken(code), p.Request, conn.d.ID, now)); err != nil {
		return "", err
	}
	s.changed(actor.ID, conn.d.ID)
	return s.redirect(p.Request, url.Values{"code": {code}}), nil
}

// ErrorRedirect sends an error of an authorization request back to the
// client.
func (s *Service) ErrorRedirect(redirect, state string, err *Error) string {
	return s.redirect(Request{RedirectURI: redirect, State: state}, url.Values{"error": {err.Code}, "error_description": {err.Description}})
}

func (s *Service) redirect(r Request, v url.Values) string {
	u, _ := url.Parse(r.RedirectURI)
	q := u.Query()
	for k, vals := range v {
		q[k] = vals
	}
	if r.State != "" {
		q.Set("state", r.State)
	}
	q.Set("iss", s.Issuer) // RFC 9207
	u.RawQuery = q.Encode()
	return u.String()
}

// ClientAuth is how a client presented itself at the token endpoint.
type ClientAuth struct {
	ID     string
	Method string
	Secret string
}

func (s *Service) client(ctx context.Context, a ClientAuth) (Client, error) {
	c, err := s.Store.Client(ctx, a.ID)
	if kernel.Is(err, kernel.NotFound) {
		return Client{}, &Error{Code: "invalid_client", Description: "unknown client"}
	}
	if err != nil {
		return Client{}, err
	}
	var hash []byte
	if a.Secret != "" {
		hash = s.Secrets.HashToken(a.Secret)
	}
	return c, c.Authenticate(a.Method, hash)
}

// Exchange turns a code into tokens.
func (s *Service) Exchange(ctx context.Context, a ClientAuth, code, redirectURI, verifier string) (Pair, error) {
	c, err := s.client(ctx, a)
	if err != nil {
		return Pair{}, err
	}
	stored, err := s.Store.TakeCode(ctx, s.Secrets.HashToken(code))
	if kernel.Is(err, kernel.NotFound) {
		return Pair{}, &Error{Code: "invalid_grant", Description: "the authorization code is invalid, expired or used"}
	}
	if err != nil {
		return Pair{}, err
	}
	if err := stored.Redeem(c.ID, redirectURI, verifier, s.Now()); err != nil {
		return Pair{}, err
	}
	return s.issue(ctx, nil, stored.ConnectionID, s.NewID())
}

// Refresh exchanges a refresh token for a new pair. A refresh token that
// comes back after it was used revokes its whole family.
func (s *Service) Refresh(ctx context.Context, a ClientAuth, refresh string) (Pair, error) {
	c, err := s.client(ctx, a)
	if err != nil {
		return Pair{}, err
	}
	invalid := &Error{Code: "invalid_grant", Description: "the refresh token is invalid, expired or used"}
	hash := s.Secrets.HashToken(refresh)
	t, conn, err := s.Store.Token(ctx, hash)
	if kernel.Is(err, kernel.NotFound) {
		return Pair{}, invalid
	}
	if err != nil {
		return Pair{}, err
	}
	if conn.d.ClientID != c.ID || !conn.Active() {
		return Pair{}, invalid
	}
	if t.Reused() {
		return Pair{}, errors.Join(invalid, s.Store.RevokeFamily(ctx, t.Family))
	}
	if err := t.UseRefresh(s.Now()); err != nil {
		return Pair{}, err
	}
	p, err := s.issue(ctx, hash, conn.d.ID, t.Family)
	if kernel.Is(err, kernel.Conflict) {
		// Used twice at the same moment: treat as reuse.
		return Pair{}, errors.Join(invalid, s.Store.RevokeFamily(ctx, t.Family))
	}
	return p, err
}

func (s *Service) issue(ctx context.Context, old []byte, connection, family uuid.UUID) (Pair, error) {
	access, refresh := s.Secrets.NewToken(), s.Secrets.NewToken()
	now := s.Now()
	tokens := NewTokens(s.Secrets.HashToken(access), s.Secrets.HashToken(refresh), connection, family, now)
	if err := s.Store.IssueTokens(ctx, old, tokens, connection, now); err != nil {
		return Pair{}, err
	}
	return Pair{Access: access, Refresh: refresh, ExpiresIn: AccessTTL}, nil
}

// Revoke ends a token (RFC 7009). Unknown tokens are no error.
func (s *Service) Revoke(ctx context.Context, a ClientAuth, token string) error {
	if _, err := s.client(ctx, a); err != nil {
		return err
	}
	return s.Store.RevokeToken(ctx, s.Secrets.HashToken(token))
}

var errToken = kernel.Fail(kernel.Unauthenticated, "the access token is invalid or expired")

// Verify returns the actor of an access token and when the token expires.
func (s *Service) Verify(ctx context.Context, token string) (kernel.Actor, time.Time, error) {
	t, conn, err := s.Store.Token(ctx, s.Secrets.HashToken(token))
	if err != nil && !kernel.Is(err, kernel.NotFound) {
		return kernel.Actor{}, time.Time{}, err
	}
	if err != nil || !t.Valid(s.Now()) {
		return kernel.Actor{}, time.Time{}, errToken
	}
	if err := s.usable(ctx, conn); err != nil {
		return kernel.Actor{}, time.Time{}, err
	}
	return conn.Actor(), t.ExpiresAt, nil
}

// usable refuses a revoked connection and one of a disabled account.
func (s *Service) usable(ctx context.Context, c *Connection) error {
	active, err := s.Accounts.Active(ctx, c.d.AccountID)
	if err == nil && (!active || !c.Active()) {
		return errToken
	}
	return err
}

// Still says whether a call that Verify let through may go on. A token that
// merely ran out since does not end it.
func (s *Service) Still(ctx context.Context, actor kernel.Actor, token string, expires time.Time) error {
	if s.Now().Before(expires) {
		_, _, err := s.Verify(ctx, token)
		return err
	}
	c, err := s.Store.Connection(ctx, actor, actor.Connection)
	if err != nil {
		return err
	}
	return s.usable(ctx, c)
}

// Connections lists the actor's connections, newest first.
func (s *Service) Connections(ctx context.Context, actor kernel.Actor) ([]ConnectionRow, error) {
	if actor.Agent() {
		return nil, kernel.Fail(kernel.Forbidden, "only a person can see connections")
	}
	return s.Store.ListConnections(ctx, actor)
}

// ChangeConnection renames a connection and sets its mailboxes.
func (s *Service) ChangeConnection(ctx context.Context, actor kernel.Actor, id uuid.UUID, version int64, name string, mailboxes []uuid.UUID) (*Connection, error) {
	c, err := s.loadConnection(ctx, actor, id, version)
	if err != nil {
		return nil, err
	}
	if err := s.Mailboxes.Owned(ctx, actor, mailboxes); err != nil {
		return nil, err
	}
	if err := c.Change(name, mailboxes); err != nil {
		return nil, err
	}
	defer s.changed(actor.ID, id)
	return s.Store.SaveConnection(ctx, actor, c)
}

// RevokeConnection ends a connection and its tokens.
func (s *Service) RevokeConnection(ctx context.Context, actor kernel.Actor, id uuid.UUID, version int64) (*Connection, error) {
	c, err := s.loadConnection(ctx, actor, id, version)
	if err != nil {
		return nil, err
	}
	if err := c.Revoke(s.Now()); err != nil {
		return nil, err
	}
	defer s.changed(actor.ID, id)
	return s.Store.SaveConnection(ctx, actor, c)
}

// RevokeConnections ends every active connection of the actor, all or none.
func (s *Service) RevokeConnections(ctx context.Context, actor kernel.Actor) error {
	rows, err := s.Connections(ctx, actor)
	if err != nil {
		return err
	}
	var list []*Connection
	for _, r := range rows {
		if c := RestoreConnection(r.ConnectionData); c.Active() {
			if err := c.Revoke(s.Now()); err != nil {
				return err
			}
			list = append(list, c)
		}
	}
	if err := s.Store.SaveConnections(ctx, actor, list); err != nil {
		return err
	}
	for _, c := range list {
		s.changed(actor.ID, c.d.ID)
	}
	return nil
}

func (s *Service) loadConnection(ctx context.Context, actor kernel.Actor, id uuid.UUID, version int64) (*Connection, error) {
	if actor.Agent() {
		return nil, kernel.Fail(kernel.Forbidden, "only a person can change connections")
	}
	c, err := s.Store.Connection(ctx, actor, id)
	if err != nil {
		return nil, err
	}
	if c.d.Version != version {
		return nil, kernel.Fail(kernel.Conflict, "the connection was changed in the meantime; reload it")
	}
	return c, nil
}
