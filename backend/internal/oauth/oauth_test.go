package oauth

import (
	"crypto/sha256"
	"encoding/base64"
	"strings"
	"testing"
	"time"
	"uuid"

	"mailgate/internal/kernel"
)

var now = time.Date(2026, 12, 15, 12, 0, 0, 0, time.UTC)

func TestRegistration(t *testing.T) {
	ok := []string{"https://claude.ai/api/mcp/auth_callback", "http://localhost:33418/callback", "http://127.0.0.1/cb", "com.example.app:/cb"}
	c, err := NewClient("id", Registration{Name: "Claude", RedirectURIs: ok, AuthMethod: AuthNone}, []byte("h"), now)
	if err != nil || c.SecretHash != nil {
		t.Fatalf("valid: %+v %v", c, err)
	}
	for _, bad := range []string{"http://example.com/cb", "javascript:alert(1)", "https://x.test/cb#f", "myapp:/cb", ""} {
		if _, err := NewClient("id", Registration{RedirectURIs: []string{bad}}, nil, now); err == nil {
			t.Errorf("%q must be refused", bad)
		}
	}
	if _, err := NewClient("id", Registration{RedirectURIs: ok, GrantTypes: []string{"client_credentials"}}, nil, now); err == nil {
		t.Error("client_credentials must be refused")
	}
	// A loopback redirect may change its port, nothing else may change.
	if !c.RedirectAllowed("http://localhost:5555/callback") || c.RedirectAllowed("http://localhost:5555/other") || c.RedirectAllowed("https://claude.ai/api/mcp/other") {
		t.Error("redirect matching")
	}
}

func challenge(v string) string {
	s := sha256.Sum256([]byte(v))
	return base64.RawURLEncoding.EncodeToString(s[:])
}

func TestRequestAndCode(t *testing.T) {
	c, _ := NewClient("cid", Registration{RedirectURIs: []string{"https://app.test/cb"}, AuthMethod: AuthNone}, nil, now)
	verifier := strings.Repeat("v", 50)
	p := AuthorizeParams{ResponseType: "code", ClientID: "cid", CodeChallenge: challenge(verifier), CodeChallengeMethod: "S256", State: "s"}
	redirect, err := ResolveRedirect(c, p)
	if err != nil || redirect != "https://app.test/cb" {
		t.Fatalf("one registered redirect is the default: %q %v", redirect, err)
	}
	for name, change := range map[string]func(*AuthorizeParams){
		"plain PKCE":     func(p *AuthorizeParams) { p.CodeChallengeMethod = "plain" },
		"no PKCE":        func(p *AuthorizeParams) { p.CodeChallenge = "" },
		"token response": func(p *AuthorizeParams) { p.ResponseType = "token" },
		"other resource": func(p *AuthorizeParams) { p.Resource = "https://other.test/mcp" },
		"other scope":    func(p *AuthorizeParams) { p.Scope = "admin" },
	} {
		q := p
		change(&q)
		if _, err := NewRequest(uuid.NewV7(), c, redirect, q, "https://mg.test/mcp", now); err == nil {
			t.Errorf("%s must be refused", name)
		}
	}
	p.Resource = "https://mg.test/mcp/"
	r, err := NewRequest(uuid.NewV7(), c, redirect, p, "https://mg.test/mcp", now)
	if err != nil || r.Expired(now.Add(RequestTTL-time.Second)) || !r.Expired(now.Add(RequestTTL)) {
		t.Fatalf("request: %+v %v", r, err)
	}
	code := NewCode([]byte("h"), r, uuid.NewV7(), now)
	if err := code.Redeem("cid", "https://app.test/cb", verifier, now.Add(30*time.Second)); err != nil {
		t.Errorf("redeem: %v", err)
	}
	for name, err := range map[string]error{
		"wrong verifier": code.Redeem("cid", "", strings.Repeat("w", 50), now),
		"other client":   code.Redeem("other", "", verifier, now),
		"other redirect": code.Redeem("cid", "https://app.test/x", verifier, now),
		"expired":        code.Redeem("cid", "", verifier, now.Add(CodeTTL)),
	} {
		if err == nil {
			t.Errorf("%s must be refused", name)
		}
	}
}

func TestConnection(t *testing.T) {
	c, _ := NewClient("cid", Registration{Name: "Claude", RedirectURIs: []string{"https://app.test/cb"}}, nil, now)
	a, b := uuid.NewV7(), uuid.NewV7()
	conn, err := NewConnection(uuid.NewV7(), uuid.NewV7(), c, "", []uuid.UUID{a, a, b}, now)
	if err != nil || conn.Data().Name != "Claude" || len(conn.Data().Mailboxes) != 2 {
		t.Fatalf("new: %+v %v", conn, err)
	}
	actor := conn.Actor()
	if !actor.Agent() || !actor.MayUse(a) || actor.MayUse(uuid.NewV7()) {
		t.Errorf("actor: %+v", actor)
	}
	if err := conn.Revoke(now); err != nil || conn.Active() {
		t.Fatal(err)
	}
	if err := conn.Change("x", nil); !kernel.Is(err, kernel.Precondition) {
		t.Errorf("a revoked connection cannot change: %v", err)
	}
}

func TestTokens(t *testing.T) {
	ts := NewTokens([]byte("a"), []byte("r"), uuid.NewV7(), uuid.NewV7(), now)
	access, refresh := ts[0], ts[1]
	if !access.Valid(now) || access.Valid(now.Add(AccessTTL)) || refresh.Valid(now) {
		t.Error("access validity")
	}
	if err := refresh.UseRefresh(now.Add(RefreshTTL - time.Second)); err != nil {
		t.Error(err)
	}
	refresh.UsedAt = now
	if !refresh.Reused() || refresh.UseRefresh(now) == nil {
		t.Error("a used refresh token is a reuse")
	}
}
