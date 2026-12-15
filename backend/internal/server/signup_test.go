package server_test

import (
	"net/http"
	"net/http/cookiejar"
	"net/url"
	"strings"
	"testing"

	"mailgate/internal/account"
	"mailgate/internal/kernel"
	"mailgate/internal/server"
)

func (w *world) admin(email string) *person {
	w.t.Helper()
	_, password, err := server.Accounts(w.db).Create(ctx, email, "Admin", true)
	if err != nil {
		w.t.Fatal(err)
	}
	return w.browser(email, password)
}

func (w *world) browser(email, password string) *person {
	jar, _ := cookiejar.New(nil)
	p := &person{w: w, c: &http.Client{Jar: jar, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}}
	if email != "" {
		p.must("AccountService/SignIn", map[string]string{"email": email, "password": password}, nil)
	}
	return p
}

func TestSignUpWithInvitation(t *testing.T) {
	w := start(t)
	admin := w.admin("admin@example.test")
	var inv struct{ Link string }
	admin.must("AccountService/CreateInvitation", map[string]any{"email": "new@example.test"}, &inv)
	u, _ := url.Parse(inv.Link)
	token := u.Query().Get("invitation")
	if u.Path != "/signup" || token == "" {
		t.Fatalf("link: %q", inv.Link)
	}

	stranger := w.browser("", "")
	if err := stranger.call("AccountService/SignUp", map[string]any{"email": "x@example.test", "name": "X", "password": "a long password"}, nil); err == nil || !strings.Contains(err.Error(), "needs an invitation") {
		t.Errorf("without an invitation: %v", err)
	}
	var check struct{ Email string }
	stranger.must("AccountService/CheckInvitation", map[string]any{"token": token}, &check)
	if check.Email != "new@example.test" {
		t.Errorf("check: %+v", check)
	}
	if err := stranger.call("AccountService/SignUp", map[string]any{"invitation": token, "email": "other@example.test", "name": "X", "password": "a long password"}, nil); err == nil {
		t.Error("an invitation for one address must not work for another")
	}
	stranger.must("AccountService/SignUp", map[string]any{"invitation": token, "email": "new@example.test", "name": "New", "password": "a long password"}, nil)
	stranger.must("AccountService/GetMe", map[string]any{}, nil) // signed in by the sign-up

	again := w.browser("", "")
	if err := again.call("AccountService/SignUp", map[string]any{"invitation": token, "email": "new@example.test", "name": "New", "password": "a long password"}, nil); err == nil || !strings.Contains(err.Error(), "already used") {
		t.Errorf("second use: %v", err)
	}
	var list struct{ Invitations []struct{ UsedAt string } }
	admin.must("AccountService/ListInvitations", map[string]any{}, &list)
	if len(list.Invitations) != 1 || list.Invitations[0].UsedAt == "" {
		t.Errorf("list: %+v", list)
	}
	if err := stranger.call("AccountService/CreateInvitation", map[string]any{}, nil); err == nil {
		t.Error("only admins invite")
	}
}

func TestGoogleIdentity(t *testing.T) {
	w := start(t)
	s := server.Accounts(w.db)
	id := account.Identity{Subject: "g-123", Email: "Jean@Gmail.test", Name: "Jean"}
	if _, _, err := s.SignInGoogle(ctx, id, "", nil); !kernel.Is(err, kernel.Forbidden) {
		t.Errorf("unknown Google account without an invitation: %v", err)
	}
	// An existing account with the same address is not taken over.
	existing, _, _ := s.Create(ctx, "jean@gmail.test", "Old", false)
	admin, _, _ := s.Create(ctx, "admin@example.test", "Admin", true)
	_, token, err := s.CreateInvitation(ctx, kernel.Actor{ID: admin.ID, Admin: true}, "")
	if err != nil {
		t.Fatal(err)
	}
	if _, _, err := s.SignInGoogle(ctx, id, token, nil); !kernel.Is(err, kernel.Exists) {
		t.Errorf("same address as an existing account: %v", err)
	}
	// Linked by the owner, Google signs in to that account.
	if _, _, err := s.SignInGoogle(ctx, id, "", &existing); err != nil {
		t.Fatal(err)
	}
	a, session, err := s.SignInGoogle(ctx, id, "", nil)
	if err != nil || a.ID != existing.ID || session == "" {
		t.Errorf("linked sign-in: %+v %v", a, err)
	}
	// A new Google account signs up with the invitation, without password.
	b, _, err := s.SignInGoogle(ctx, account.Identity{Subject: "g-456", Email: "anna@gmail.test", Name: "Anna"}, token, nil)
	if err != nil || b.PasswordHash != "" {
		t.Fatalf("sign-up with Google: %+v %v", b, err)
	}
	if err := s.UnlinkGoogle(ctx, b); !kernel.Is(err, kernel.Precondition) {
		t.Errorf("unlinking the only way in: %v", err)
	}
}
