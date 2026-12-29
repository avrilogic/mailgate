package server_test

import (
	"bytes"
	"context"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"log/slog"
	"net"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/modelcontextprotocol/go-sdk/mcp"

	"mailgate/internal/platform/config"
	"mailgate/internal/platform/mailtest"
	"mailgate/internal/server"
)

// specs/003-file-upload.

const maxFile = 15 << 20

func blob(n int) ([]byte, string) {
	b := make([]byte, n)
	_, _ = rand.Read(b)
	sum := sha256.Sum256(b)
	return b, hex.EncodeToString(sum[:])
}

type ticket struct{ ID, Token, Curl, Browser string }

func newTicket(t *testing.T, s *mcp.ClientSession, args map[string]any) ticket {
	t.Helper()
	out, msg := tool(t, s, "create_upload", args)
	if msg != "" {
		t.Fatal(msg)
	}
	k := ticket{ID: fmt.Sprint(out["upload_id"]), Curl: fmt.Sprint(out["curl"]), Browser: fmt.Sprint(out["browser_url"])}
	_, k.Token, _ = strings.Cut(k.Browser, "#")
	if k.Token == "" || out["max_bytes"] != float64(maxFile) {
		t.Fatalf("create_upload: %v", out)
	}
	return k
}

// put sends a file and returns the status and the answer.
func put(t *testing.T, w *world, token string, body io.Reader, header ...string) (int, map[string]any) {
	t.Helper()
	req, _ := http.NewRequest(http.MethodPut, w.base+"/upload", body)
	req.Header.Set("X-Upload-Token", token)
	for i := 0; i < len(header); i += 2 {
		req.Header.Set(header[i], header[i+1])
	}
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	var out map[string]any
	_ = json.NewDecoder(resp.Body).Decode(&out)
	return resp.StatusCode, out
}

func wantStatus(t *testing.T, w *world, what, token string, body io.Reader, want int) {
	t.Helper()
	if got, out := put(t, w, token, body); got != want {
		t.Errorf("%s: %d %v, want %d", what, got, out, want)
	}
}

func (w *world) rows(table string) (n int) {
	w.t.Helper()
	if err := w.db.QueryRow(ctx, "SELECT count(*) FROM "+table).Scan(&n); err != nil {
		w.t.Fatal(err)
	}
	return n
}

func (w *world) sql(q string, args ...any) {
	w.t.Helper()
	if _, err := w.db.Exec(ctx, q, args...); err != nil {
		w.t.Fatal(err)
	}
}

func attach(d draft, k ticket) map[string]any {
	return map[string]any{"draft_id": d.ID, "version": d.Version, "upload_id": k.ID}
}

// The way an agent goes: the command as it is, the largest file, then the
// mail itself. No token shows up in the log.
func TestUploadWithCurlAndSend(t *testing.T) {
	sh, err := exec.LookPath("sh")
	if err != nil {
		t.Skip("no shell")
	}
	var log bytes.Buffer
	old := slog.Default()
	slog.SetDefault(slog.New(slog.NewTextHandler(&log, nil)))
	defer slog.SetDefault(old)

	w := start(t)
	jean := w.person("jean@example.test")
	box := jean.mailbox("Work")
	jean.levelLimit(box, "SEND_LEVEL_DIRECT", 0)
	s, _ := jean.agent(box)
	data, sum := blob(maxFile)
	file := filepath.Join(t.TempDir(), "groß und lang.zip")
	if err := os.WriteFile(file, data, 0o600); err != nil {
		t.Fatal(err)
	}
	k := newTicket(t, s, map[string]any{"name": "backup.zip", "size": len(data), "sha256": sum, "content_type": "application/zip"})
	cmd := exec.Command(sh, "-c", strings.Replace(k.Curl, "FILE_PATH", filepath.ToSlash(file), 1))
	cmd.Env = append(os.Environ(), "NO_PROXY=127.0.0.1")
	out, err := cmd.CombinedOutput()
	if err != nil || !strings.Contains(string(out), sum) {
		t.Fatalf("%s\n%v %s", k.Curl, err, out)
	}

	d, _ := draftOf(t, s, "create_draft", map[string]any{"mailbox_id": box, "to": []string{"tax@advisor.test"}, "subject": "Backup", "text": "Attached."})
	res, msg := tool(t, s, "add_attachment", attach(d, k))
	if msg != "" {
		t.Fatal(msg)
	}
	f := res["attachments"].([]any)[0].(map[string]any)
	if f["name"] != "backup.zip" || f["type"] != "application/zip" || f["size"] != float64(len(data)) || f["sha256"] != sum {
		t.Errorf("attachment: %v", f)
	}
	if n := w.rows("upload_chunks"); n != 0 {
		t.Errorf("%d pieces stay behind", n)
	}
	d, msg = draftOf(t, s, "send_draft", map[string]any{"draft_id": d.ID, "version": res["version"]})
	if d.State != "sent" {
		t.Fatalf("send: %+v %s", d, msg)
	}
	sent := w.mail.Sent()
	_, rest, _ := strings.Cut(string(sent[len(sent)-1].Data), "name=backup.zip")
	_, rest, _ = strings.Cut(rest, "\r\n\r\n")
	enc, _, _ := strings.Cut(rest, "\r\n--")
	got, err := base64.StdEncoding.DecodeString(strings.ReplaceAll(enc, "\r\n", ""))
	if err != nil || !bytes.Equal(got, data) {
		t.Errorf("the sent file differs: %d bytes, %v", len(got), err)
	}
	if strings.Contains(log.String(), k.Token) {
		t.Error("the token is in the log")
	}
}

func TestUploadRefusals(t *testing.T) {
	w := start(t)
	jean := w.person("jean@example.test")
	s, _ := jean.agent(jean.mailbox("Work"))
	small, sum := blob(5000)

	k := newTicket(t, s, map[string]any{"name": "a.pdf"})
	big, _ := blob(maxFile + 1)
	wantStatus(t, w, "too large", k.Token, bytes.NewReader(big), 413)
	wantStatus(t, w, "too large without a length", k.Token, io.MultiReader(bytes.NewReader(big)), 413)
	wantStatus(t, w, "no token", "", bytes.NewReader(small), 404)
	wantStatus(t, w, "wrong token", "wrong", bytes.NewReader(small), 404)
	wantStatus(t, w, "the id is no token", k.ID, bytes.NewReader(small), 404)

	// The announced file only; the same token may try again.
	k = newTicket(t, s, map[string]any{"name": "a.pdf", "size": 5000, "sha256": strings.ToUpper(sum)})
	bad := bytes.Clone(small)
	bad[77] ^= 1
	wantStatus(t, w, "changed", k.Token, bytes.NewReader(bad), 422)
	wantStatus(t, w, "too short", k.Token, bytes.NewReader(small[:4999]), 422)
	wantStatus(t, w, "empty", k.Token, bytes.NewReader(nil), 422)

	// Broken off in the middle.
	c, err := net.Dial("tcp", strings.TrimPrefix(w.base, "http://"))
	if err != nil {
		t.Fatal(err)
	}
	_, _ = io.WriteString(c, "PUT /upload HTTP/1.1\r\nHost: x\r\nX-Upload-Token: "+k.Token+"\r\nContent-Length: 5000\r\n\r\nhalf")
	w.until("the transfer runs", `SELECT count(*) = 1 FROM uploads WHERE state = 'receiving'`)
	wantStatus(t, w, "while another one runs", k.Token, bytes.NewReader(small), 409)
	c.Close()
	w.until("the ticket is open again", `SELECT count(*) = 0 FROM uploads WHERE state = 'receiving'`)
	if n := w.rows("upload_chunks"); n != 0 {
		t.Errorf("%d pieces of failed transfers stay behind", n)
	}

	code, out := put(t, w, k.Token, bytes.NewReader(small))
	if code != 201 || out["sha256"] != sum || out["upload_id"] != k.ID || out["name"] != "a.pdf" || out["size"] != float64(5000) {
		t.Errorf("good at last: %d %v", code, out)
	}
	wantStatus(t, w, "a second file", k.Token, bytes.NewReader(small), 409)

	// A transfer that died with the service does not block the ticket.
	k = newTicket(t, s, map[string]any{"name": "a.pdf"})
	w.sql(`UPDATE uploads SET state = 'receiving', attempt = 1, receiving_since = now() - interval '11 minutes' WHERE id = $1`, k.ID)
	w.sql(`INSERT INTO upload_chunks VALUES ($1, 1, 0, 'old')`, k.ID)
	if code, out := put(t, w, k.Token, bytes.NewReader(small)); code != 201 || out["sha256"] != sum {
		t.Errorf("after a dead transfer: %d %v", code, out)
	}

	k = newTicket(t, s, map[string]any{"name": "a.pdf"})
	w.sql(`UPDATE accounts SET disabled_at = now()`)
	wantStatus(t, w, "disabled account", k.Token, bytes.NewReader(small), 404)
	w.sql(`UPDATE accounts SET disabled_at = NULL`)
	w.sql(`UPDATE uploads SET expires_at = now() - interval '1 second'`)
	wantStatus(t, w, "expired", k.Token, bytes.NewReader(small), 404)
	hctx, cancel := context.WithCancel(ctx)
	defer cancel()
	go server.Housekeeping(hctx, config.Config{}, w.db)
	w.until("expired uploads are deleted", `SELECT count(*) = 0 FROM uploads`)
	if n := w.rows("upload_chunks"); n != 0 {
		t.Errorf("%d pieces outlive their upload", n)
	}

	for i := range 20 {
		newTicket(t, s, map[string]any{"name": fmt.Sprintf("%d.pdf", i)})
	}
	if _, msg := tool(t, s, "create_upload", map[string]any{"name": "one more.pdf"}); !strings.Contains(msg, "20 uploads") {
		t.Errorf("the 21st: %q", msg)
	}
}

// until waits for a condition in the database.
func (w *world) until(what, query string) {
	w.t.Helper()
	for range 100 {
		var ok bool
		if err := w.db.QueryRow(ctx, query).Scan(&ok); err != nil {
			w.t.Fatal(err)
		}
		if ok {
			return
		}
		time.Sleep(30 * time.Millisecond)
	}
	w.t.Fatalf("not in time: %s", what)
}

func TestUploadOnlyOnce(t *testing.T) {
	w := start(t)
	jean, other := w.person("jean@example.test"), w.person("other@example.test")
	box := jean.mailbox("Work")
	jean.level(box, "SEND_LEVEL_APPROVE")
	s, _ := jean.agent(box)
	data, sum := blob(200_000)
	k := newTicket(t, s, map[string]any{"name": "a.pdf"})
	d, _ := draftOf(t, s, "create_draft", map[string]any{"mailbox_id": box, "subject": "x", "text": "x"})
	if _, msg := tool(t, s, "add_attachment", attach(d, k)); !strings.Contains(msg, "no file yet") {
		t.Errorf("before the file is there: %q", msg)
	}

	together := func(n int, f func() bool) (ok int) {
		var wg sync.WaitGroup
		var mu sync.Mutex
		for range n {
			wg.Go(func() {
				if f() {
					mu.Lock()
					ok++
					mu.Unlock()
				}
			})
		}
		wg.Wait()
		return ok
	}
	if n := together(20, func() bool {
		code, _ := put(t, w, k.Token, bytes.NewReader(data))
		if code != 201 && code != 409 {
			t.Errorf("status %d", code)
		}
		return code == 201
	}); n != 1 {
		t.Errorf("%d transfers succeeded", n)
	}

	// Somebody else does not see it.
	theirs := other.mailbox("Theirs")
	other.level(theirs, "SEND_LEVEL_APPROVE")
	theirAgent, _ := other.agent(theirs)
	od, _ := draftOf(t, theirAgent, "create_draft", map[string]any{"mailbox_id": theirs, "subject": "x", "text": "x"})
	if _, msg := tool(t, theirAgent, "add_attachment", attach(od, k)); !strings.Contains(msg, "no such upload") {
		t.Errorf("another account: %q", msg)
	}
	// A stale draft leaves the upload as it is.
	stale := d
	stale.Version--
	if _, msg := tool(t, s, "add_attachment", attach(stale, k)); !strings.Contains(msg, "changed in the meantime") {
		t.Errorf("stale draft: %q", msg)
	}
	for _, args := range []map[string]any{{"draft_id": d.ID, "version": d.Version}, {"draft_id": d.ID, "version": d.Version, "upload_id": k.ID, "data": "aGk=", "name": "a"}} {
		if _, msg := tool(t, s, "add_attachment", args); !strings.Contains(msg, "exactly one") {
			t.Errorf("neither or both: %q", msg)
		}
	}

	// Twenty drafts want the same file at the same time; one gets it.
	drafts := make(chan draft, 20)
	for range 20 {
		x, _ := draftOf(t, s, "create_draft", map[string]any{"mailbox_id": box, "subject": "x", "text": "x"})
		drafts <- x
	}
	if n := together(20, func() bool {
		args := attach(<-drafts, k)
		args["name"] = "Übersicht.pdf"
		out, msg := tool(t, s, "add_attachment", args)
		if msg == "" {
			f := out["attachments"].([]any)[0].(map[string]any)
			if f["name"] != "Übersicht.pdf" || f["type"] != "application/pdf" || f["sha256"] != sum {
				t.Errorf("attachment: %v", f)
			}
		}
		return msg == ""
	}); n != 1 {
		t.Errorf("%d drafts got the file", n)
	}
	if n := w.rows("draft_files"); n != 1 {
		t.Errorf("%d files on drafts", n)
	}
}

// Another limit counts everywhere, and what the mail server does not take is
// said before anybody approves it.
func TestOtherLimits(t *testing.T) {
	w := startWith(t, mailtest.StartWithLimit(t, 10<<20), nil)
	jean := w.person("jean@example.test")
	box := jean.mailbox("Work")
	jean.levelLimit(box, "SEND_LEVEL_APPROVE", 0)
	s, _ := jean.agent(box)

	// The server says 15 MB; an admin sets 22 while the agent is connected.
	set := func(version int, mb any) string {
		err := jean.call("AdminService/UpdateSettings", map[string]any{"version": version, "settings": map[string]any{"maxAttachmentMb": mb}}, nil)
		if err != nil {
			return err.Error()
		}
		return ""
	}
	if msg := set(0, 22); !strings.Contains(msg, "permission_denied") {
		t.Errorf("a person who is no admin changes settings: %q", msg)
	}
	w.sql(`UPDATE accounts SET is_admin = true`)
	if msg := set(0, 101); !strings.Contains(msg, "1 to 100 MB") {
		t.Errorf("out of range: %q", msg)
	}
	if msg := set(0, 22); msg != "" {
		t.Fatalf("set: %s", msg)
	}
	for _, old := range []int{0, 7} {
		if msg := set(old, 23); !strings.Contains(msg, "aborted") {
			t.Errorf("version %d overwrites: %q", old, msg)
		}
	}
	var platform struct {
		Settings, DefaultSettings struct{ MaxAttachmentMb int }
		SettingsVersion           string
	}
	jean.must("AdminService/GetPlatform", map[string]any{}, &platform)
	if platform.Settings.MaxAttachmentMb != 22 || platform.DefaultSettings.MaxAttachmentMb != 15 || platform.SettingsVersion != "1" {
		t.Errorf("platform: %+v", platform)
	}

	list, err := s.ListTools(ctx, nil)
	if err != nil {
		t.Fatal(err)
	}
	said := map[string]string{}
	for _, x := range list.Tools {
		said[x.Name] = x.Description
	}
	if !strings.Contains(said["create_upload"], "up to 22 MB") || !strings.Contains(said["add_attachment"], "at most 22 MB, 22 MB per draft") || !strings.Contains(said["get_attachment"], "At most 15 MB") {
		t.Errorf("descriptions: %v", said)
	}
	resp, err := http.Get(w.base + "/upload")
	if err != nil {
		t.Fatal(err)
	}
	page, _ := io.ReadAll(resp.Body)
	resp.Body.Close()
	if !strings.Contains(string(page), fmt.Sprintf("Number('%d')", 22<<20)) {
		t.Error("the page does not know the limit")
	}

	upload := func(size int) ticket {
		out, msg := tool(t, s, "create_upload", map[string]any{"name": "a.bin"})
		if msg != "" || out["max_bytes"] != float64(22<<20) {
			t.Fatalf("create_upload: %v %s", out, msg)
		}
		_, token, _ := strings.Cut(fmt.Sprint(out["browser_url"]), "#")
		data, _ := blob(size)
		code, answer := put(t, w, token, bytes.NewReader(data))
		if size > 22<<20 {
			if code != 413 || !strings.Contains(fmt.Sprint(answer["error"]), "22 MB") {
				t.Errorf("over the limit: %d %v", code, answer)
			}
		} else if code != 201 {
			t.Fatalf("%d bytes: %d %v", size, code, answer)
		}
		return ticket{ID: fmt.Sprint(out["upload_id"])}
	}
	upload(22<<20 + 1)

	large := func() (draft, string) {
		d, _ := draftOf(t, s, "create_draft", map[string]any{"mailbox_id": box, "to": []string{"tax@advisor.test"}, "subject": "x", "text": "x"})
		out, msg := tool(t, s, "add_attachment", attach(d, upload(22<<20)))
		if msg != "" {
			t.Fatal(msg)
		}
		d, msg = draftOf(t, s, "send_draft", map[string]any{"draft_id": d.ID, "version": out["version"]})
		return d, msg
	}
	// With approval: refused at once, and nothing waits for the owner.
	if _, msg := large(); !strings.Contains(msg, "the mail server takes at most 10.0 MB") {
		t.Errorf("with approval: %q", msg)
	}
	var waiting int
	if err := w.db.QueryRow(ctx, "SELECT count(*) FROM drafts WHERE state <> 'draft'").Scan(&waiting); err != nil || waiting != 0 {
		t.Errorf("%d drafts left the state draft: %v", waiting, err)
	}
	// Without: failed with the reason, and nothing left.
	jean.levelLimit(box, "SEND_LEVEL_DIRECT", 0)
	if d, msg := large(); d.State != "failed" || msg != "" {
		t.Errorf("without approval: %+v %q", d, msg)
	}
	var reason string
	if err := w.db.QueryRow(ctx, "SELECT last_error FROM drafts WHERE state = 'failed'").Scan(&reason); err != nil || !strings.Contains(reason, "the mail server takes at most 10.0 MB") {
		t.Errorf("reason: %q %v", reason, err)
	}
	if n := len(w.mail.Sent()); n != 0 {
		t.Errorf("%d messages left", n)
	}
	// What fits still goes.
	d, _ := draftOf(t, s, "create_draft", map[string]any{"mailbox_id": box, "to": []string{"tax@advisor.test"}, "subject": "x", "text": "x"})
	out, _ := tool(t, s, "add_attachment", attach(d, upload(5<<20)))
	if d, msg := draftOf(t, s, "send_draft", map[string]any{"draft_id": d.ID, "version": out["version"]}); d.State != "sent" {
		t.Errorf("5 MB: %+v %s", d, msg)
	}
	// Empty again: the server's default counts.
	if msg := set(1, nil); msg != "" {
		t.Fatalf("back to the default: %s", msg)
	}
	if out, msg := tool(t, s, "create_upload", map[string]any{"name": "a.bin"}); out["max_bytes"] != float64(maxFile) {
		t.Errorf("after going back: %v %s", out, msg)
	}
}

func TestUploadPage(t *testing.T) {
	w := start(t)
	jean := w.person("jean@example.test")
	s, _ := jean.agent(jean.mailbox("Work"))
	k := newTicket(t, s, map[string]any{"name": "document.pdf"})
	resp, err := http.Get(k.Browser)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	page, _ := io.ReadAll(resp.Body)
	h := resp.Header
	if resp.StatusCode != 200 || h.Get("Referrer-Policy") != "no-referrer" || h.Get("Cache-Control") != "no-store" ||
		!strings.HasPrefix(h.Get("Content-Security-Policy"), "default-src 'none'") {
		t.Errorf("page: %d %v", resp.StatusCode, h)
	}
	if strings.Contains(string(page), "{{") || strings.Contains(string(page), "http://") || strings.Contains(string(page), "https://") {
		t.Error("the page has an open placeholder or loads from elsewhere")
	}
	// The picked file brings its own name and type.
	code, out := put(t, w, k.Token, strings.NewReader("jpeg"), "X-Upload-Name", url.PathEscape("Foto Übersicht.jpg"), "Content-Type", "image/jpeg")
	if code != 201 || out["name"] != "Foto Übersicht.jpg" {
		t.Errorf("picked file: %d %v", code, out)
	}
	req, _ := http.NewRequest(http.MethodPost, w.base+"/upload", nil)
	if resp, err := http.DefaultClient.Do(req); err != nil || resp.StatusCode != 405 || resp.Header.Get("Allow") == "" {
		t.Errorf("POST: %v %v", resp, err)
	}
}

func TestReportIssue(t *testing.T) {
	var got map[string]any
	postgate := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if strings.HasSuffix(r.URL.Path, "/SubmitReport") {
			_ = json.NewDecoder(r.Body).Decode(&got)
			_, _ = w.Write([]byte(`{"ticketId":"t1","number":42}`))
			return
		}
		_, _ = w.Write([]byte(`{}`))
	}))
	defer postgate.Close()
	w := startWith(t, mailtest.Start(t), func(c *config.Config) {
		c.PostgateURL, c.PostgateKey = postgate.URL, config.Secret{Value: "pgk_test"}
	})
	jean := w.person("jean@example.test")
	s, _ := jean.agent(jean.mailbox("Work"))
	out, msg := tool(t, s, "report_issue", map[string]any{"kind": "bug", "title": "Search is slow", "text": "Took a minute.", "tool": "search_messages", "request_id": "r1"})
	if msg != "" || out["number"] != float64(42) {
		t.Fatalf("report_issue: %v %s", out, msg)
	}
	if got["source"] != "SOURCE_AGENT" || got["title"] != "Search is slow" {
		t.Errorf("sent to postgate: %v", got)
	}
	// The person sees what their agent reported.
	var mine struct {
		Reports []struct {
			Number int
			Title  string
		}
	}
	jean.must("ReportService/ListMyReports", map[string]any{}, &mine)
	if len(mine.Reports) != 1 || mine.Reports[0].Number != 42 {
		t.Errorf("my reports: %+v", mine)
	}

	// Without a postgate there is no such tool.
	plain := start(t)
	anna := plain.person("anna@example.test")
	ps, _ := anna.agent(anna.mailbox("Work"))
	list, err := ps.ListTools(ctx, nil)
	if err != nil {
		t.Fatal(err)
	}
	for _, x := range list.Tools {
		if x.Name == "report_issue" {
			t.Error("report_issue is offered without a postgate")
		}
	}
}
