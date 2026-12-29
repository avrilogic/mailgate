package server_test

import (
	"context"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"testing/fstest"

	"github.com/jackc/pgx/v5/pgxpool"

	"mailgate/internal/platform/config"
	"mailgate/internal/server"
)

// The API tests (webui/tests/api) run without the web app, so this one puts
// both together. Nothing here needs a database; /readyz says so.
func TestAppAndAPITogether(t *testing.T) {
	db, err := pgxpool.New(context.Background(), "postgres://nobody@127.0.0.1:1/none")
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	key := filepath.Join(t.TempDir(), "key")
	if err := os.WriteFile(key, make([]byte, 32), 0o600); err != nil {
		t.Fatal(err)
	}
	cfg := config.Config{PublicURL: "https://mail.example.test", SecretKey: config.Secret{File: key}, MaxAttachmentMB: 15}
	h, err := server.Handler(cfg, db, fstest.MapFS{"index.html": {Data: []byte("the app")}}, server.Extra{})
	if err != nil {
		t.Fatal(err)
	}
	for _, c := range []struct {
		method, path string
		code         int
		body         string
	}{
		{"GET", "/", 200, "the app"},
		{"GET", "/mailboxes/1", 200, "the app"},
		{"POST", "/mcp", 401, "no bearer token"},
		{"GET", "/.well-known/oauth-protected-resource/mcp", 200, "https://mail.example.test/mcp"},
		{"GET", "/.well-known/oauth-authorization-server", 200, "https://mail.example.test/oauth/token"},
		{"POST", "/", 405, "method not allowed"},
		{"GET", "/healthz", 200, "ok"},
		{"GET", "/readyz", 503, "database unavailable"},
		{"POST", "/mailgate.v1.AccountService/GetMe", 401, "please sign in"},
	} {
		r := httptest.NewRequest(c.method, c.path, strings.NewReader("{}"))
		r.Header.Set("Content-Type", "application/json")
		w := httptest.NewRecorder()
		h.ServeHTTP(w, r)
		if w.Code != c.code || !strings.Contains(w.Body.String(), c.body) {
			t.Errorf("%s %s: %d %q, want %d %q", c.method, c.path, w.Code, w.Body, c.code, c.body)
		}
	}
}
