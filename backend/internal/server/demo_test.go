package server_test

import (
	"bytes"
	"net"
	"net/http/httptest"
	"os"
	"path/filepath"
	"testing"
	"time"

	"mailgate/internal/platform/config"
	"mailgate/internal/platform/mailtest"
	"mailgate/internal/platform/testdb"
	"mailgate/internal/platform/webui"
	"mailgate/internal/server"
)

// TestDemo runs mailgate with the built web app and sample data, for the
// screenshots in docu/images (scripts/screenshots.mjs). It only runs when
// MAILGATE_DEMO names a folder: it writes the sign-in there and serves on
// 127.0.0.1:8899 until the file "stop" appears in that folder (at most 30 min).
func TestDemo(t *testing.T) {
	dir := os.Getenv("MAILGATE_DEMO")
	if dir == "" {
		t.Skip("set MAILGATE_DEMO to a folder to run the demo")
	}
	db := testdb.New(t)
	mt := mailtest.Start(t)
	key := filepath.Join(t.TempDir(), "key")
	_ = os.WriteFile(key, bytes.Repeat([]byte{1}, 32), 0o600)
	ln, err := net.Listen("tcp", "127.0.0.1:8899")
	if err != nil {
		t.Fatal(err)
	}
	base := "http://127.0.0.1:8899"
	files := filepath.Join(dir, "files")
	if err := os.MkdirAll(files, 0o700); err != nil {
		t.Fatal(err)
	}
	cfg := config.Config{PublicURL: base, FilesDir: files, SecretKey: config.Secret{File: key}, MailPorts: mt.Ports(), MailAllowPrivate: true, MaxAttachmentMB: 15}
	h, err := server.Handler(cfg, db, webui.Embedded(), server.Extra{MailTLS: mt.Client})
	if err != nil {
		t.Fatal(err)
	}
	srv := httptest.NewUnstartedServer(h)
	srv.Listener.Close()
	srv.Listener = ln
	srv.Start()
	defer srv.Close()
	w := &world{t: t, db: db, base: base, mail: mt}

	email := "jean@example.test"
	_, password, err := server.Accounts(db).Create(ctx, email, "Jean", true)
	if err != nil {
		t.Fatal(err)
	}
	_ = os.WriteFile(filepath.Join(dir, "signin"), []byte(email+"\n"+password+"\n"), 0o600)
	jean := w.signIn(email, password)

	mail := func(from, subject, date, id, text string) string {
		return "From: " + from + "\r\nTo: jean@example.test\r\nSubject: " + subject + "\r\nDate: " + date +
			"\r\nMessage-ID: <" + id + ">\r\nContent-Type: text/plain\r\n\r\n" + text + "\r\n"
	}
	mt.Add(t, "INBOX", mail("Anna Berg <anna@friends.test>", "Dinner on Friday?", "Tue, 15 Dec 2026 09:12:00 +0100", "d1@friends.test", "Hi Jean, are you free on Friday evening? Anna"))
	mt.Add(t, "INBOX", mail("Northwind Bank <info@bank.test>", "Your December statement", "Tue, 15 Dec 2026 08:03:00 +0100", "s1@bank.test", "Your statement is ready."))
	mt.Add(t, "INBOX", mail("Tom Weber <tom@work.test>", "Quarterly numbers", "Mon, 14 Dec 2026 17:40:00 +0100", "q1@work.test", "Could you send me the numbers by Wednesday?"))

	work := jean.mailbox("Work")
	jean.level(work, "SEND_LEVEL_ALLOWLIST", "*@work.test")
	private := jean.mailbox("Private")
	s, _ := jean.agent(work, private)
	if _, err := db.Exec(ctx, `UPDATE connections SET name = 'Claude'`); err != nil {
		t.Fatal(err)
	}

	tool(t, s, "list_mailboxes", nil)
	tool(t, s, "search_messages", map[string]any{"mailbox_id": private, "folder": "INBOX", "query": "dinner"})
	d, _ := draftOf(t, s, "create_draft", map[string]any{"mailbox_id": private, "to": []string{"anna@friends.test"}, "subject": "Re: Dinner on Friday?",
		"text": "Hi Anna,\n\nFriday works for me. 7 pm at the usual place?\n\nJean"})
	draftOf(t, s, "send_draft", map[string]any{"draft_id": d.ID, "version": d.Version})
	n, _ := draftOf(t, s, "create_draft", map[string]any{"mailbox_id": work, "to": []string{"tom@work.test"}, "subject": "Re: Quarterly numbers",
		"text": "Hi Tom,\n\nhere are the numbers for Q4. Revenue is up 12 %.\n\nJean"})
	draftOf(t, s, "send_draft", map[string]any{"draft_id": n.ID, "version": n.Version})
	q, _ := draftOf(t, s, "create_draft", map[string]any{"mailbox_id": work, "to": []string{"boss@corp.test"}, "subject": "I quit", "text": "I quit."})
	draftOf(t, s, "send_draft", map[string]any{"draft_id": q.ID, "version": q.Version})
	jean.must("DraftService/RejectDraft", map[string]any{"id": q.ID, "version": jean.draft(q.ID).Version, "note": "Not today."}, nil)

	_ = os.WriteFile(filepath.Join(dir, "ready"), nil, 0o600)
	t.Log("demo on", base)
	for end := time.Now().Add(30 * time.Minute); time.Now().Before(end); time.Sleep(time.Second) {
		if _, err := os.Stat(filepath.Join(dir, "stop")); err == nil {
			return
		}
	}
}
