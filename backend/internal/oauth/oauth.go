// Package oauth makes mailgate its own OAuth 2.1 authorization server for its
// MCP endpoint: clients register themselves (RFC 7591), a person grants one of
// them access to some of their mailboxes (a connection), and the client gets
// tokens bound to that connection. This package holds the rules; the HTTP
// endpoints are in web/, SQL in pg/, the connection list of the web app in
// rpc/.
package oauth

import (
	"crypto/sha256"
	"crypto/subtle"
	"encoding/base64"
	"fmt"
	"net/url"
	"slices"
	"strings"
	"time"
	"unicode/utf8"
	"uuid"

	"mailgate/internal/kernel"
)

const (
	// RequestTTL is how long a person has for the consent page.
	RequestTTL = 10 * time.Minute
	// CodeTTL is how long an authorization code lives.
	CodeTTL = time.Minute
	// AccessTTL and RefreshTTL are the lives of tokens.
	AccessTTL  = time.Hour
	RefreshTTL = 30 * 24 * time.Hour

	maxName      = 100
	maxRedirects = 10
	maxURI       = 500
	maxState     = 500
)

// Scope is the only scope mailgate knows.
const Scope = "mail"

// Auth methods at the token endpoint.
const (
	AuthNone        = "none"
	AuthSecretPost  = "client_secret_post"
	AuthSecretBasic = "client_secret_basic"
)

// Error is an OAuth error with its code (RFC 6749 §5.2, §4.1.2.1).
type Error struct {
	Code        string
	Description string
}

func (e *Error) Error() string { return e.Code + ": " + e.Description }

func fail(code, format string, args ...any) error {
	return &Error{Code: code, Description: fmt.Sprintf(format, args...)}
}

// Client is a registered client.
type Client struct {
	ID           string
	Name         string
	RedirectURIs []string
	SecretHash   []byte
	AuthMethod   string
	CreatedAt    time.Time
}

// Registration is what a client asks for.
type Registration struct {
	Name          string
	RedirectURIs  []string
	AuthMethod    string
	GrantTypes    []string
	ResponseTypes []string
}

// NewClient checks a registration. secretHash is nil for public clients.
func NewClient(id string, r Registration, secretHash []byte, now time.Time) (Client, error) {
	if r.AuthMethod == "" {
		r.AuthMethod = AuthSecretBasic
	}
	if !slices.Contains([]string{AuthNone, AuthSecretPost, AuthSecretBasic}, r.AuthMethod) {
		return Client{}, fail("invalid_client_metadata", "token_endpoint_auth_method must be none, client_secret_post or client_secret_basic")
	}
	for _, g := range r.GrantTypes {
		if g != "authorization_code" && g != "refresh_token" {
			return Client{}, fail("invalid_client_metadata", "grant type %q is not supported", g)
		}
	}
	for _, t := range r.ResponseTypes {
		if t != "code" {
			return Client{}, fail("invalid_client_metadata", "response type %q is not supported", t)
		}
	}
	if len(r.RedirectURIs) == 0 || len(r.RedirectURIs) > maxRedirects {
		return Client{}, fail("invalid_redirect_uri", "give 1 to %d redirect URIs", maxRedirects)
	}
	for _, u := range r.RedirectURIs {
		if err := checkRedirect(u); err != nil {
			return Client{}, err
		}
	}
	name := strings.TrimSpace(r.Name)
	if name == "" {
		name = "Unnamed client"
	}
	if utf8.RuneCountInString(name) > maxName {
		name = string([]rune(name)[:maxName])
	}
	if r.AuthMethod == AuthNone {
		secretHash = nil
	}
	return Client{ID: id, Name: name, RedirectURIs: slices.Clone(r.RedirectURIs), SecretHash: secretHash, AuthMethod: r.AuthMethod, CreatedAt: now}, nil
}

// checkRedirect allows https, http on loopback, and private-use schemes of
// native apps (RFC 8252); never fragments.
func checkRedirect(raw string) error {
	u, err := url.Parse(raw)
	if err != nil || len(raw) > maxURI || u.Fragment != "" || u.Scheme == "" {
		return fail("invalid_redirect_uri", "%q is not a valid redirect URI", raw)
	}
	switch u.Scheme {
	case "https":
		if u.Host == "" {
			return fail("invalid_redirect_uri", "%q has no host", raw)
		}
	case "http":
		if !loopback(u) {
			return fail("invalid_redirect_uri", "plain http is allowed for localhost only, not %q", raw)
		}
	case "javascript", "data", "file", "vbscript":
		return fail("invalid_redirect_uri", "scheme %q is not allowed", u.Scheme)
	default:
		if !strings.Contains(u.Scheme, ".") {
			return fail("invalid_redirect_uri", "a custom scheme must be a reverse domain name such as com.example.app, not %q", u.Scheme)
		}
	}
	return nil
}

func loopback(u *url.URL) bool {
	h := u.Hostname()
	return h == "localhost" || h == "127.0.0.1" || h == "::1"
}

// RedirectAllowed matches exactly, except that a loopback redirect may use
// any port (RFC 8252 §7.3).
func (c Client) RedirectAllowed(raw string) bool {
	if slices.Contains(c.RedirectURIs, raw) {
		return true
	}
	u, err := url.Parse(raw)
	if err != nil || u.Scheme != "http" || !loopback(u) {
		return false
	}
	for _, r := range c.RedirectURIs {
		v, err := url.Parse(r)
		if err == nil && v.Scheme == "http" && loopback(v) && v.Hostname() == u.Hostname() && v.Path == u.Path {
			return true
		}
	}
	return false
}

// Authenticate checks the client's secret at the token endpoint. hash is the
// hash of the presented secret, empty if none.
func (c Client) Authenticate(method string, hash []byte) error {
	if c.AuthMethod == AuthNone {
		return nil // public client: PKCE carries the proof
	}
	if method == AuthNone || len(hash) == 0 || subtle.ConstantTimeCompare(hash, c.SecretHash) != 1 {
		return &Error{Code: "invalid_client", Description: "client authentication failed"}
	}
	return nil
}

// AuthorizeParams are the query of an authorization request.
type AuthorizeParams struct {
	ResponseType        string
	ClientID            string
	RedirectURI         string
	CodeChallenge       string
	CodeChallengeMethod string
	State               string
	Resource            string
	Scope               string
}

// Request waits for the person's consent.
type Request struct {
	ID            uuid.UUID
	ClientID      string
	RedirectURI   string
	CodeChallenge string
	State         string
	Resource      string
	Scope         string
	ExpiresAt     time.Time
}

// ResolveRedirect decides where errors of an authorization request may go.
// Without a known client and an allowed redirect URI there is nowhere safe:
// the error is shown to the person instead (RFC 6749 §4.1.2.1).
func ResolveRedirect(c Client, p AuthorizeParams) (string, error) {
	if p.RedirectURI == "" && len(c.RedirectURIs) == 1 {
		return c.RedirectURIs[0], nil
	}
	if !c.RedirectAllowed(p.RedirectURI) {
		return "", kernel.Fail(kernel.Invalid, "the redirect URI %q is not registered for this client", p.RedirectURI)
	}
	return p.RedirectURI, nil
}

// NewRequest checks the rest of an authorization request. Its errors go back
// to the client's redirect URI.
func NewRequest(id uuid.UUID, c Client, redirect string, p AuthorizeParams, resource string, now time.Time) (Request, error) {
	if p.ResponseType != "code" {
		return Request{}, &Error{Code: "unsupported_response_type", Description: "only response_type=code is supported"}
	}
	if p.CodeChallengeMethod != "S256" || len(p.CodeChallenge) < 43 || len(p.CodeChallenge) > 128 {
		return Request{}, &Error{Code: "invalid_request", Description: "PKCE with code_challenge_method=S256 is required"}
	}
	if p.Resource != "" && strings.TrimRight(p.Resource, "/") != resource {
		return Request{}, &Error{Code: "invalid_target", Description: "the only resource here is " + resource}
	}
	if len(p.State) > maxState {
		return Request{}, &Error{Code: "invalid_request", Description: "state is too long"}
	}
	for s := range strings.FieldsSeq(p.Scope) {
		if s != Scope {
			return Request{}, &Error{Code: "invalid_scope", Description: "the only scope is " + Scope}
		}
	}
	return Request{
		ID: id, ClientID: c.ID, RedirectURI: redirect, CodeChallenge: p.CodeChallenge,
		State: p.State, Resource: resource, Scope: Scope, ExpiresAt: now.Add(RequestTTL),
	}, nil
}

// Expired reports a request the person took too long for.
func (r Request) Expired(now time.Time) bool { return !now.Before(r.ExpiresAt) }

// Code is an authorization code, stored by its hash.
type Code struct {
	Hash          []byte
	ConnectionID  uuid.UUID
	ClientID      string
	RedirectURI   string
	CodeChallenge string
	Resource      string
	ExpiresAt     time.Time
}

// NewCode issues a code for a granted request.
func NewCode(hash []byte, r Request, connection uuid.UUID, now time.Time) Code {
	return Code{
		Hash: hash, ConnectionID: connection, ClientID: r.ClientID, RedirectURI: r.RedirectURI,
		CodeChallenge: r.CodeChallenge, Resource: r.Resource, ExpiresAt: now.Add(CodeTTL),
	}
}

// Redeem checks a code against the token request. A code is taken from the
// store before this runs, so it works once whatever the outcome.
func (c Code) Redeem(clientID, redirectURI, verifier string, now time.Time) error {
	invalid := &Error{Code: "invalid_grant", Description: "the authorization code is invalid, expired or used"}
	if !now.Before(c.ExpiresAt) || clientID != c.ClientID {
		return invalid
	}
	if redirectURI != "" && redirectURI != c.RedirectURI {
		return &Error{Code: "invalid_grant", Description: "redirect_uri differs from the authorization request"}
	}
	if len(verifier) < 43 || len(verifier) > 128 {
		return &Error{Code: "invalid_grant", Description: "code_verifier is missing or malformed"}
	}
	sum := sha256.Sum256([]byte(verifier))
	if subtle.ConstantTimeCompare([]byte(base64.RawURLEncoding.EncodeToString(sum[:])), []byte(c.CodeChallenge)) != 1 {
		return &Error{Code: "invalid_grant", Description: "code_verifier does not match the code_challenge"}
	}
	return nil
}

// Kind of a token.
type Kind string

const (
	Access  Kind = "access"
	Refresh Kind = "refresh"
)

// Token is stored by its hash. Tokens of one family descend from the same
// authorization code; when a used refresh token comes back, the whole family
// is revoked (OAuth 2.1 §4.3.1).
type Token struct {
	Hash         []byte
	ConnectionID uuid.UUID
	Kind         Kind
	Family       uuid.UUID
	ExpiresAt    time.Time
	UsedAt       time.Time
}

// Pair is what the token endpoint hands out, in clear.
type Pair struct {
	Access    string
	Refresh   string
	ExpiresIn time.Duration
}

// NewTokens makes the stored side of a pair.
func NewTokens(access, refresh []byte, connection, family uuid.UUID, now time.Time) []Token {
	return []Token{
		{Hash: access, ConnectionID: connection, Kind: Access, Family: family, ExpiresAt: now.Add(AccessTTL)},
		{Hash: refresh, ConnectionID: connection, Kind: Refresh, Family: family, ExpiresAt: now.Add(RefreshTTL)},
	}
}

// Reused reports a refresh token that was already exchanged: somebody else
// may have it.
func (t Token) Reused() bool { return t.Kind == Refresh && !t.UsedAt.IsZero() }

// UseRefresh checks a refresh token before it is exchanged.
func (t Token) UseRefresh(now time.Time) error {
	if t.Kind != Refresh || !now.Before(t.ExpiresAt) || !t.UsedAt.IsZero() {
		return &Error{Code: "invalid_grant", Description: "the refresh token is invalid, expired or used"}
	}
	return nil
}

// Valid reports an access token that may be used.
func (t Token) Valid(now time.Time) bool { return t.Kind == Access && now.Before(t.ExpiresAt) }
