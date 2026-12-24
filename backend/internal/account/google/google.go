// Package google signs people in with their Google account (OpenID Connect,
// authorization code with PKCE). It is a redirect flow, so it is plain HTTP
// and not part of the Connect contract.
package google

import (
	"context"
	"crypto/rand"
	"encoding/base64"
	"encoding/json"
	"errors"
	"log/slog"
	"net/http"
	"strings"
	"sync"
	"time"

	"github.com/coreos/go-oidc/v3/oidc"
	"golang.org/x/oauth2"

	"mailgate/internal/account"
	"mailgate/internal/kernel"
)

const (
	issuer     = "https://accounts.google.com"
	flowCookie = "mailgate_google"
	flowLength = 10 * time.Minute
)

// Handler serves /auth/google/start and /auth/google/callback.
type Handler struct {
	Service      *account.Service
	ClientID     string
	ClientSecret string
	// PublicURL is mailgate's address; the callback is below it.
	PublicURL string
	// SessionCookie and CookieSecure are those of the session the account
	// module's rpc sets.
	SessionCookie string
	CookieSecure  bool

	mu       sync.Mutex
	provider *oidc.Provider
}

// Mount adds the endpoints.
func (h *Handler) Mount(mux *http.ServeMux) {
	mux.HandleFunc("GET /auth/google/start", h.start)
	mux.HandleFunc("GET /auth/google/callback", h.callback)
}

// discover finds Google's endpoints once; until it works, sign-in fails.
func (h *Handler) discover(ctx context.Context) (*oidc.Provider, error) {
	h.mu.Lock()
	defer h.mu.Unlock()
	if h.provider != nil {
		return h.provider, nil
	}
	ctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), 10*time.Second)
	defer cancel()
	p, err := oidc.NewProvider(ctx, issuer)
	if err != nil {
		return nil, err
	}
	h.provider = p
	return p, nil
}

func (h *Handler) config(p *oidc.Provider) *oauth2.Config {
	return &oauth2.Config{
		ClientID: h.ClientID, ClientSecret: h.ClientSecret, Endpoint: p.Endpoint(),
		RedirectURL: h.PublicURL + "/auth/google/callback", Scopes: []string{oidc.ScopeOpenID, "email", "profile"},
	}
}

// flow is what the start remembers for the callback, in a short cookie.
type flow struct {
	State      string `json:"s"`
	Nonce      string `json:"n"`
	Verifier   string `json:"v"`
	Invitation string `json:"i,omitempty"`
	Link       bool   `json:"l,omitempty"`
	Next       string `json:"x,omitempty"`
}

func random() string {
	b := make([]byte, 24)
	_, _ = rand.Read(b)
	return base64.RawURLEncoding.EncodeToString(b)
}

func (h *Handler) cookie(name, value string, maxAge time.Duration) *http.Cookie {
	return &http.Cookie{Name: name, Value: value, Path: "/", MaxAge: int(maxAge.Seconds()), HttpOnly: true, Secure: h.CookieSecure, SameSite: http.SameSiteLaxMode}
}

// safeNext keeps the browser on this site.
func safeNext(next string) string {
	// Browsers drop tabs and line breaks and read \ as /, so "/<tab>/other.site"
	// would leave this site too.
	strange := strings.ContainsFunc(next, func(c rune) bool { return c < ' ' || c == 0x7f || c == '\\' })
	if strange || !strings.HasPrefix(next, "/") || strings.HasPrefix(next, "//") {
		return "/"
	}
	return next
}

func (h *Handler) start(w http.ResponseWriter, r *http.Request) {
	p, err := h.discover(r.Context())
	if err != nil {
		slog.Error("google discovery failed", "err", err)
		h.fail(w, r, offline)
		return
	}
	q := r.URL.Query()
	f := flow{State: random(), Nonce: random(), Verifier: oauth2.GenerateVerifier(), Invitation: q.Get("invitation"), Link: q.Get("link") == "1", Next: safeNext(q.Get("next"))}
	raw, _ := json.Marshal(f)
	http.SetCookie(w, h.cookie(flowCookie, base64.RawURLEncoding.EncodeToString(raw), flowLength))
	to := h.config(p).AuthCodeURL(f.State, oidc.Nonce(f.Nonce), oauth2.S256ChallengeOption(f.Verifier), oauth2.SetAuthURLParam("prompt", "select_account"))
	http.Redirect(w, r, to, http.StatusFound)
}

// Codes of what can go wrong. The page has the words for them
// (webui/src/lib/account/google.ts): a text in the address would let every
// link show anything on the sign-in page.
const (
	offline      = "google_offline"
	expired      = "google_expired"
	cancelled    = "google_cancelled"
	refused      = "google_refused"
	signedOut    = "google_signed_out"
	unknown      = "google_unknown"
	exists       = "google_exists"
	taken        = "google_taken"
	invitation   = "google_invitation"
	otherAddress = "google_other_address"
	disabled     = "google_disabled"
	failed       = "google_failed"
)

// code says what an error of SignInGoogle means for the person.
func code(err error, f flow) string {
	switch {
	case errors.Is(err, account.ErrDisabled):
		return disabled // Google confirmed that it is their account
	case kernel.Is(err, kernel.Unauthenticated):
		return refused
	case kernel.Is(err, kernel.Forbidden) && f.Invitation != "":
		return otherAddress
	case kernel.Is(err, kernel.Forbidden):
		return unknown
	case kernel.Is(err, kernel.Exists) && f.Link:
		return taken
	case kernel.Is(err, kernel.Exists):
		return exists
	case kernel.Is(err, kernel.NotFound), kernel.Is(err, kernel.Precondition):
		return invitation
	}
	slog.Error("google sign-in failed", "err", err)
	return failed
}

func (h *Handler) fail(w http.ResponseWriter, r *http.Request, code string) {
	http.Redirect(w, r, "/login?error="+code, http.StatusFound)
}

func (h *Handler) callback(w http.ResponseWriter, r *http.Request) {
	ctx := r.Context()
	c, err := r.Cookie(flowCookie)
	http.SetCookie(w, h.cookie(flowCookie, "", -time.Second))
	var f flow
	if err == nil {
		raw, _ := base64.RawURLEncoding.DecodeString(c.Value)
		err = json.Unmarshal(raw, &f)
	}
	q := r.URL.Query()
	if err != nil || f.State == "" || q.Get("state") != f.State {
		h.fail(w, r, expired)
		return
	}
	if e := q.Get("error"); e != "" {
		h.fail(w, r, cancelled)
		return
	}
	p, err := h.discover(ctx)
	if err != nil {
		h.fail(w, r, offline)
		return
	}
	id, err := h.identity(ctx, p, q.Get("code"), f)
	if err != nil {
		slog.Warn("google sign-in refused", "err", err)
		h.fail(w, r, refused)
		return
	}
	var linkTo *account.Account
	if f.Link {
		sc, err := r.Cookie(h.SessionCookie)
		if err != nil {
			h.fail(w, r, signedOut)
			return
		}
		a, err := h.Service.Authenticate(ctx, sc.Value)
		if err != nil {
			h.fail(w, r, signedOut)
			return
		}
		linkTo = &a
	}
	_, token, err := h.Service.SignInGoogle(ctx, id, f.Invitation, linkTo)
	if err != nil {
		if f.Link {
			http.Redirect(w, r, "/account?error="+code(err, f), http.StatusFound)
			return
		}
		h.fail(w, r, code(err, f))
		return
	}
	if token != "" {
		http.SetCookie(w, h.cookie(h.SessionCookie, token, account.SessionLength))
	}
	if f.Link {
		f.Next = "/account"
	}
	http.Redirect(w, r, f.Next, http.StatusFound)
}

func (h *Handler) identity(ctx context.Context, p *oidc.Provider, code string, f flow) (account.Identity, error) {
	tok, err := h.config(p).Exchange(ctx, code, oauth2.VerifierOption(f.Verifier))
	if err != nil {
		return account.Identity{}, err
	}
	raw, ok := tok.Extra("id_token").(string)
	if !ok {
		return account.Identity{}, errors.New("no id_token")
	}
	idt, err := p.Verifier(&oidc.Config{ClientID: h.ClientID}).Verify(ctx, raw)
	if err != nil {
		return account.Identity{}, err
	}
	if idt.Nonce != f.Nonce {
		return account.Identity{}, errors.New("nonce mismatch")
	}
	var claims struct {
		Email    string `json:"email"`
		Verified bool   `json:"email_verified"`
		Name     string `json:"name"`
	}
	if err := idt.Claims(&claims); err != nil {
		return account.Identity{}, err
	}
	if !claims.Verified {
		return account.Identity{}, errors.New("e-mail not verified")
	}
	return account.Identity{Subject: idt.Subject, Email: claims.Email, Name: claims.Name}, nil
}
