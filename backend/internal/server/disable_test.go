package server_test

import (
	"context"
	"crypto/ecdh"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"net/url"
	"strings"
	"sync/atomic"
	"testing"
	"time"
	"uuid"

	"connectrpc.com/connect/v2"
	"connectrpc.com/connect/v2/connecthttp"
	"github.com/modelcontextprotocol/go-sdk/auth"
	"github.com/modelcontextprotocol/go-sdk/mcp"

	pb "mailgate/gen/mailgate/v1"
	"mailgate/gen/mailgate/v1/mailgatev1connect"
	"mailgate/internal/account"
	"mailgate/internal/platform/recheck"
	"mailgate/internal/push"
	pushpg "mailgate/internal/push/pg"
	"mailgate/internal/push/webpush"
	"mailgate/internal/server"
)

// specs/002-disable-accounts. What was cut must be over within this time.
const soon = recheck.Every + 3*time.Second

// watch opens the live stream; the channel gets the error it ends with.
func (p *person) watch() <-chan error {
	p.w.t.Helper()
	ctx, cancel := context.WithCancel(context.Background())
	p.w.t.Cleanup(cancel)
	client := mailgatev1connect.NewLiveServiceClient(connect.NewClient(connecthttp.NewTransport(p.c, p.w.base)))
	stream, err := client.Watch(ctx, &pb.WatchRequest{})
	if err != nil {
		p.w.t.Fatal(err)
	}
	ended := make(chan error, 1)
	go func() {
		for {
			if _, err := stream.Receive(); err != nil {
				ended <- err
				return
			}
		}
	}()
	return ended
}

func cut(t *testing.T, what string, ended <-chan error, why string) {
	t.Helper()
	select {
	case err := <-ended:
		if err == nil || !strings.Contains(err.Error(), why) {
			t.Errorf("%s ended with %v, want %q", what, err, why)
		}
	case <-time.After(soon):
		t.Errorf("%s still runs after %v", what, soon)
	}
}

func runs(t *testing.T, what string, ended <-chan error) {
	t.Helper()
	select {
	case err := <-ended:
		t.Errorf("%s must go on: %v", what, err)
	default:
	}
}

// slowCall starts a call of an agent that hangs in the mail server.
func (w *world) slowCall(s *mcp.ClientSession, mailbox string) <-chan error {
	w.t.Helper()
	if _, err := w.db.Exec(ctx, `UPDATE mailboxes SET imap_port = $2 WHERE id = $1`, mailbox, w.mail.StuckPort); err != nil {
		w.t.Fatal(err)
	}
	ended := make(chan error, 1)
	go func() {
		_, err := s.CallTool(ctx, &mcp.CallToolParams{Name: "list_folders", Arguments: map[string]any{"mailbox_id": mailbox}})
		ended <- err
	}()
	select {
	case <-w.mail.Stuck:
	case <-time.After(5 * time.Second):
		w.t.Fatal("the call did not reach the mail server")
	}
	return ended
}

func accessToken(t *testing.T, h *auth.AuthorizationCodeHandler) (access, refresh string) {
	t.Helper()
	ts, err := h.TokenSource(ctx)
	if err != nil {
		t.Fatal(err)
	}
	tok, err := ts.Token()
	if err != nil {
		t.Fatal(err)
	}
	return tok.AccessToken, tok.RefreshToken
}

// token calls the token endpoint and returns the OAuth error, if any.
func (w *world) token(form url.Values) string {
	w.t.Helper()
	resp, err := http.PostForm(w.base+"/oauth/token", form)
	if err != nil {
		w.t.Fatal(err)
	}
	defer resp.Body.Close()
	var out struct{ Error string }
	_ = json.NewDecoder(resp.Body).Decode(&out)
	return out.Error
}

// consented is an authorization the person allowed but the client has not
// exchanged yet.
func (p *person) consented(clientID string, mailboxes ...string) url.Values {
	t := p.w.t
	t.Helper()
	verifier := strings.Repeat("v", 50)
	sum := sha256.Sum256([]byte(verifier))
	redirect := "http://127.0.0.1:9/callback"
	resp, err := p.c.Get(p.w.base + "/oauth/authorize?" + url.Values{
		"response_type": {"code"}, "client_id": {clientID}, "redirect_uri": {redirect},
		"code_challenge": {base64.RawURLEncoding.EncodeToString(sum[:])}, "code_challenge_method": {"S256"},
	}.Encode())
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	consent, _ := url.Parse(resp.Header.Get("Location"))
	var out struct{ RedirectURL string }
	p.must("ConnectionService/DecideAuthorization", map[string]any{"id": consent.Query().Get("request"), "allow": true, "mailboxIds": mailboxes}, &out)
	back, _ := url.Parse(out.RedirectURL)
	return url.Values{"grant_type": {"authorization_code"}, "client_id": {clientID}, "redirect_uri": {redirect},
		"code": {back.Query().Get("code")}, "code_verifier": {verifier}}
}

func refusedWith(t *testing.T, what string, err error, words string) {
	t.Helper()
	if err == nil || !strings.Contains(err.Error(), words) {
		t.Errorf("%s: %v, want %q", what, err, words)
	}
}

func TestDisableAccount(t *testing.T) {
	t.Parallel()
	w := start(t)
	accounts := server.Accounts(w.db)
	admin := w.admin("admin@example.test")
	a, password, err := accounts.Create(ctx, "jean@example.test", "Jean", false)
	if err != nil {
		t.Fatal(err)
	}
	google := account.Identity{Subject: "g-1", Email: "jean@gmail.test"}
	if _, _, err := accounts.SignInGoogle(ctx, google, "", &a); err != nil {
		t.Fatal(err)
	}
	jean := w.signIn(a.Email, password)
	box := jean.mailbox("Work")
	s, h := jean.agent(box)
	access, refresh := accessToken(t, h)
	clientID := registeredClient(t, w)
	code := jean.consented(clientID, box)
	stream, call := jean.watch(), w.slowCall(s, box)
	adminStream := admin.watch()

	refusedWith(t, "disabling by a person", jean.call("AccountService/DisableAccount", map[string]any{"id": a.ID}, nil), "only an admin")
	var out struct{ Account struct{ DisabledAt string } }
	admin.must("AccountService/DisableAccount", map[string]any{"id": a.ID}, &out)
	if out.Account.DisabledAt == "" {
		t.Error("the answer must say since when it is disabled")
	}

	// Refused at once (1.1, 1.3).
	refusedWith(t, "the session", jean.call("AccountService/GetMe", map[string]any{}, nil), "please sign in")
	if got := mcpStatus(t, w.base, access); got != http.StatusUnauthorized {
		t.Errorf("the access token: %d", got)
	}
	if got := w.token(url.Values{"grant_type": {"refresh_token"}, "refresh_token": {refresh}, "client_id": {clientID}}); got != "invalid_grant" {
		t.Errorf("the refresh token: %q", got)
	}
	if got := w.token(code); got != "invalid_grant" {
		t.Errorf("the code: %q", got)
	}

	// Cut within seconds (2.1, 2.2); nobody else is.
	cut(t, "the stream", stream, "please sign in")
	cut(t, "the agent's call", call, "access token is invalid")
	runs(t, "the admin's stream", adminStream)

	// Signing in: only the owner learns why (1.2).
	stranger := w.browser("", "")
	signIn := func(email, password string) error {
		return stranger.call("AccountService/SignIn", map[string]string{"email": email, "password": password}, nil)
	}
	refusedWith(t, "the right password", signIn(a.Email, password), "disabled")
	wrong, unknown := signIn(a.Email, "wrong"), signIn("nobody@example.test", "wrong")
	if wrong == nil || unknown == nil || wrong.Error() != unknown.Error() {
		t.Errorf("a stranger must see no difference: %v / %v", wrong, unknown)
	}
	if _, _, err := accounts.SignInGoogle(ctx, google, "", nil); err != account.ErrDisabled {
		t.Errorf("Google: %v", err)
	}

	// Everything ended in the database too. Rows that a request under way
	// left behind are refused while disabled and gone after enabling.
	left := func() (n int) {
		t.Helper()
		if err := w.db.QueryRow(ctx, `SELECT (SELECT count(*) FROM sessions WHERE account_id = $1)
			+ (SELECT count(*) FROM oauth_tokens t JOIN connections c ON c.id = t.connection_id WHERE c.account_id = $1)
			+ (SELECT count(*) FROM oauth_codes k JOIN connections c ON c.id = k.connection_id WHERE c.account_id = $1)`, a.ID).Scan(&n); err != nil {
			t.Fatal(err)
		}
		return n
	}
	if n := left(); n != 0 {
		t.Errorf("%d sessions, tokens or codes are left", n)
	}
	hash := accounts.Secrets.HashToken
	later := time.Now().Add(time.Hour)
	if _, err := w.db.Exec(ctx, `INSERT INTO sessions VALUES ($1, $2, now(), $3)`, hash("late"), a.ID, later); err != nil {
		t.Fatal(err)
	}
	if _, err := w.db.Exec(ctx, `INSERT INTO oauth_tokens SELECT $1, id, 'access', id, $3 FROM connections WHERE account_id = $2 LIMIT 1`, hash("late"), a.ID, later); err != nil {
		t.Fatal(err)
	}
	if _, err := accounts.Authenticate(ctx, "late"); err == nil {
		t.Error("a late session must be refused")
	}
	if got := mcpStatus(t, w.base, "late"); got != http.StatusUnauthorized {
		t.Errorf("a late token: %d", got)
	}

	// Enabled again: the person and their things are back, old access is not (1.4).
	admin.must("AccountService/EnableAccount", map[string]any{"id": a.ID}, nil)
	if n := left(); n != 0 {
		t.Errorf("%d late rows woke up", n)
	}
	refusedWith(t, "the old session", jean.call("AccountService/GetMe", map[string]any{}, nil), "please sign in")
	if got := mcpStatus(t, w.base, access); got != http.StatusUnauthorized {
		t.Errorf("the old token: %d", got)
	}
	jean = w.signIn(a.Email, password)
	jean.must("MailboxService/GetMailbox", map[string]any{"id": box}, nil)
	var conns struct{ Connections []struct{ RevokedAt string } }
	jean.must("ConnectionService/ListConnections", map[string]any{}, &conns)
	if len(conns.Connections) != 1 || conns.Connections[0].RevokedAt != "" {
		t.Errorf("the grant must still be there: %+v", conns)
	}
	if _, _, err := accounts.SignInGoogle(ctx, google, "", nil); err != nil {
		t.Errorf("Google after enabling: %v", err)
	}
}

func TestLastAdminStays(t *testing.T) {
	t.Parallel()
	w := start(t)
	one := w.admin("one@example.test")
	var me struct{ Account struct{ ID string } }
	one.must("AccountService/GetMe", map[string]any{}, &me)
	disable := func(p *person, id string) error {
		return p.call("AccountService/DisableAccount", map[string]any{"id": id}, nil)
	}
	refusedWith(t, "the last admin", disable(one, me.Account.ID), "last account that can manage others")
	refusedWith(t, "an unknown account", disable(one, uuid.NewV7().String()), "no such account")
	refusedWith(t, "enabling an active one", one.call("AccountService/EnableAccount", map[string]any{"id": me.Account.ID}, nil), "not disabled")

	// With a second admin the first may go; then the second is the last.
	two := w.admin("two@example.test")
	if err := disable(one, me.Account.ID); err != nil {
		t.Fatal(err)
	}
	refusedWith(t, "the disabled admin", one.call("AccountService/ListAccounts", map[string]any{}, nil), "please sign in")
	refusedWith(t, "disabling twice", disable(two, me.Account.ID), "already disabled")
	two.must("AccountService/GetMe", map[string]any{}, &me)
	refusedWith(t, "the last admin again", disable(two, me.Account.ID), "last account that can manage others")
}

func TestPasswordChangeEnds(t *testing.T) {
	t.Parallel()
	w := start(t)
	a, password, err := server.Accounts(w.db).Create(ctx, "jean@example.test", "Jean", false)
	if err != nil {
		t.Fatal(err)
	}
	here, there := w.signIn(a.Email, password), w.signIn(a.Email, password)
	box := here.mailbox("Work")
	s, h := here.agent(box)
	access, _ := accessToken(t, h)
	hereStream, thereStream, call := here.watch(), there.watch(), w.slowCall(s, box)

	// Without the choice (3.1): the other browser ends, this one and the
	// agent go on.
	next := "a new long password"
	here.must("AccountService/ChangePassword", map[string]any{"currentPassword": password, "newPassword": next}, nil)
	refusedWith(t, "the other session", there.call("AccountService/GetMe", map[string]any{}, nil), "please sign in")
	cut(t, "the other stream", thereStream, "please sign in")
	here.must("AccountService/GetMe", map[string]any{}, nil)
	if got := mcpStatus(t, w.base, access); got != http.StatusOK {
		t.Errorf("the agent must keep its access: %d", got)
	}
	runs(t, "this stream", hereStream)
	runs(t, "the agent's call", call)

	// With it (3.2). A wrong password ends nothing.
	with := func(current string) error {
		return here.call("AccountService/ChangePassword", map[string]any{"currentPassword": current, "newPassword": next + "!", "endConnections": true}, nil)
	}
	refusedWith(t, "a wrong password", with("wrong"), "current password is wrong")
	if got := mcpStatus(t, w.base, access); got != http.StatusOK {
		t.Errorf("a refused change must end nothing: %d", got)
	}
	if err := with(next); err != nil {
		t.Fatal(err)
	}
	if got := mcpStatus(t, w.base, access); got != http.StatusUnauthorized {
		t.Errorf("the agent's token: %d", got)
	}
	cut(t, "the agent's call", call, "access token is invalid")
	var conns struct{ Connections []struct{ RevokedAt string } }
	here.must("ConnectionService/ListConnections", map[string]any{}, &conns)
	if len(conns.Connections) != 1 || conns.Connections[0].RevokedAt == "" {
		t.Errorf("the list must show it as disconnected: %+v", conns)
	}
	runs(t, "this stream", hereStream)

	// Signing out ends the stream of another tab (2.1).
	here.must("AccountService/SignOut", map[string]any{}, nil)
	cut(t, "the stream of a signed-out browser", hereStream, "please sign in")
}

// 1.6, with the real sender against a push service on localhost.
func TestDisabledGetsNoPush(t *testing.T) {
	t.Parallel()
	w := start(t)
	admin := w.admin("admin@example.test")
	accounts := server.Accounts(w.db)
	a, _, err := accounts.Create(ctx, "jean@example.test", "Jean", false)
	if err != nil {
		t.Fatal(err)
	}
	var got atomic.Int32
	service := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		got.Add(1)
		w.WriteHeader(http.StatusCreated)
	}))
	defer service.Close()
	keys, err := webpush.Generate()
	if err != nil {
		t.Fatal(err)
	}
	sender, err := webpush.FromKeys([]byte(keys), "https://mail.example.test", service.Client().Transport)
	if err != nil {
		t.Fatal(err)
	}
	device, _ := ecdh.P256().GenerateKey(rand.Reader)
	store := pushpg.NewStore(w.db)
	if err := store.Save(ctx, push.Subscription{
		ID: uuid.NewV7(), AccountID: a.ID, Endpoint: service.URL + "/push", CreatedAt: time.Now(),
		P256dh: base64.RawURLEncoding.EncodeToString(device.PublicKey().Bytes()), Auth: base64.RawURLEncoding.EncodeToString(make([]byte, 16)),
	}, 1); err != nil {
		t.Fatal(err)
	}
	pushes := &push.Service{Store: store, Accounts: accounts, Sender: sender}
	notify := func(want int32) {
		t.Helper()
		pushes.Notify(ctx, a.ID, push.Message{Title: "t"})
		if n := got.Swap(0); n != want {
			t.Errorf("%d messages left, want %d", n, want)
		}
	}
	notify(1)
	admin.must("AccountService/DisableAccount", map[string]any{"id": a.ID}, nil)
	notify(0)
	admin.must("AccountService/EnableAccount", map[string]any{"id": a.ID}, nil)
	notify(1)
}
