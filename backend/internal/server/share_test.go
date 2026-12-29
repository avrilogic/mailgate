package server_test

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"io"
	"mime/quotedprintable"
	"net"
	"net/http"
	"os"
	"regexp"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/modelcontextprotocol/go-sdk/mcp"

	"mailgate/internal/platform/config"
	"mailgate/internal/platform/mailtest"
	"mailgate/internal/server"
)

// specs/005-share-links.

type fileLink struct {
	URL       string
	Available bool
	LastDay   string
	Downloads int
	EndedAt   string
}

type ownDraft struct {
	ID, Version, State string
	Attachments        []struct {
		ID   string
		Link *fileLink
	}
}

// sharing is mailgate with a folder for files, where everything over 1 MB
// goes out as a link.
func sharing(t *testing.T) (w *world, dir string, cfg config.Config, jean *person, box string, s *mcp.ClientSession) {
	dir = t.TempDir()
	w = startWith(t, mailtest.Start(t), func(c *config.Config) { c.FilesDir, cfg = dir, *c })
	cfg.FilesDir = dir
	jean = w.person("jean@example.test")
	w.sql(`UPDATE accounts SET is_admin = true`)
	jean.must("AdminService/UpdateSettings", map[string]any{"settings": map[string]any{"maxAttachmentMb": 1, "shareLinks": true, "spaceGb": 2}}, nil)
	box = jean.mailbox("Work")
	jean.levelLimit(box, "SEND_LEVEL_DIRECT", 0)
	s, _ = jean.agent(box)
	return w, dir, cfg, jean, box, s
}

func files(t *testing.T, dir string) int {
	t.Helper()
	list, err := os.ReadDir(dir)
	if err != nil {
		t.Fatal(err)
	}
	return len(list)
}

func (p *person) own(id string) ownDraft {
	p.w.t.Helper()
	var out struct{ Draft ownDraft }
	p.must("DraftService/GetDraft", map[string]any{"id": id}, &out)
	return out.Draft
}

// withFile makes a draft with a file that goes out as a link.
func withFile(t *testing.T, w *world, s *mcp.ClientSession, box, name, text string, data []byte) draft {
	t.Helper()
	out, msg := tool(t, s, "create_upload", map[string]any{"name": name, "size": len(data)})
	if msg != "" || out["max_bytes"] != float64(2<<30) {
		t.Fatalf("create_upload: %v %s", out, msg)
	}
	_, token, _ := strings.Cut(fmt.Sprint(out["browser_url"]), "#")
	if code, answer := put(t, w, token, bytes.NewReader(data)); code != 201 {
		t.Fatalf("put: %d %v", code, answer)
	}
	d, _ := draftOf(t, s, "create_draft", map[string]any{"mailbox_id": box, "to": []string{"tax@advisor.test"}, "subject": "Backup", "text": text, "html": "<p>" + text + "</p>"})
	res, msg := tool(t, s, "add_attachment", map[string]any{"draft_id": d.ID, "version": d.Version, "upload_id": out["upload_id"]})
	if msg != "" {
		t.Fatal(msg)
	}
	if f := res["attachments"].([]any)[0].(map[string]any); f["link"] != true || f["name"] != name {
		t.Fatalf("attachment: %v", f)
	}
	d.Version = res["version"].(float64)
	return d
}

func get(t *testing.T, url string, header ...string) (*http.Response, []byte) {
	t.Helper()
	req, _ := http.NewRequest(http.MethodGet, url, nil)
	for i := 0; i < len(header); i += 2 {
		req.Header.Set(header[i], header[i+1])
	}
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	b, _ := io.ReadAll(resp.Body)
	return resp, b
}

// From the agent's file to the recipient's disk, and until the owner ends it.
func TestShareAsLink(t *testing.T) {
	w, dir, _, jean, box, s := sharing(t)
	list, err := s.ListTools(ctx, nil)
	if err != nil {
		t.Fatal(err)
	}
	for _, x := range list.Tools {
		if x.Name == "create_upload" && !strings.Contains(x.Description, "up to 2 GB). A file over 1 MB goes out as a download link") {
			t.Errorf("create_upload: %s", x.Description)
		}
	}
	data, sum := blob(5 << 20)
	d := withFile(t, w, s, box, "Büro & Backup.zip", "Hallo, anbei das Backup.", data)
	if n := w.rows("upload_chunks") + w.rows("draft_files"); n != 0 || files(t, dir) != 1 {
		t.Errorf("%d rows with bytes, %d files", n, files(t, dir))
	}
	sent, msg := draftOf(t, s, "send_draft", map[string]any{"draft_id": d.ID, "version": d.Version})
	if sent.State != "sent" {
		t.Fatalf("send: %+v %s", sent, msg)
	}
	mails := w.mail.Sent()
	raw := mails[len(mails)-1].Data
	body, _ := io.ReadAll(quotedprintable.NewReader(bytes.NewReader(raw)))
	day := time.Now().UTC().AddDate(0, 0, 30)
	if len(raw) > 10_000 || !strings.Contains(string(body), "Download: Büro & Backup.zip (5 MB)") || !strings.Contains(string(body), "<b>Büro &amp; Backup.zip</b>") ||
		!strings.Contains(string(body), fmt.Sprintf("Verfügbar bis %d. ", day.Day())) || strings.Contains(string(body), "multipart/mixed") {
		t.Errorf("the mail (%d bytes):\n%s", len(raw), body)
	}
	link := regexp.MustCompile(`http://\S+/f/[A-Z2-7]{26}`).FindString(string(body))

	// The page, and what only looks: nothing counts as a download.
	resp, page := get(t, link)
	if h := resp.Header; resp.StatusCode != 200 || !strings.Contains(string(page), "<h1>Büro &amp; Backup.zip</h1>") || strings.Contains(string(page), "{{") ||
		h.Get("X-Robots-Tag") != "noindex" || !strings.HasPrefix(h.Get("Content-Security-Policy"), "default-src 'none'") {
		t.Errorf("page: %d %v\n%s", resp.StatusCode, h, page)
	}
	if resp, err := http.Head(link + "/download"); err != nil || resp.StatusCode != 200 || resp.ContentLength != 5<<20 {
		t.Errorf("HEAD: %v %v", resp, err)
	}
	if resp, b := get(t, link+"/download", "Range", "bytes=-10"); resp.StatusCode != 206 || !bytes.Equal(b, data[len(data)-10:]) {
		t.Errorf("the last bytes: %d, %d bytes", resp.StatusCode, len(b))
	}
	if f := jean.own(d.ID).Attachments[0].Link; !f.Available || f.Downloads != 0 || f.URL != link || f.LastDay != day.Format(time.DateOnly) {
		t.Errorf("before a download: %+v", f)
	}

	// Broken off, then the rest: one download.
	resp, first := get(t, link+"/download", "Range", "bytes=0-1999999")
	h := resp.Header
	if resp.StatusCode != 206 || h.Get("Content-Type") != "application/octet-stream" || h.Get("X-Accel-Buffering") != "no" || !strings.HasPrefix(h.Get("Content-Security-Policy"), "sandbox") ||
		!strings.HasPrefix(h.Get("Content-Disposition"), "attachment; filename*=utf-8''B%C3%BCro") {
		t.Errorf("download: %d %v", resp.StatusCode, h)
	}
	resp, rest := get(t, link+"/download", "Range", "bytes=2000000-", "If-Range", h.Get("ETag"))
	if got := sha256.Sum256(append(first, rest...)); resp.StatusCode != 206 || hex.EncodeToString(got[:]) != sum {
		t.Errorf("resumed: %d, the file differs", resp.StatusCode)
	}
	w.until("the download counts", `SELECT downloads = 1 AND downloaded_at IS NOT NULL FROM shared_files`)
	if f := jean.own(d.ID).Attachments[0].Link; f.Downloads != 1 || f.LastDay != time.Now().UTC().AddDate(0, 0, 7).Format(time.DateOnly) {
		t.Errorf("after a download: %+v", f)
	}

	// The sent mail keeps its link until the owner ends it.
	if _, msg := tool(t, s, "delete_draft", map[string]any{"draft_id": d.ID, "version": sent.Version}); !strings.Contains(msg, "stop sharing") {
		t.Errorf("delete with a link: %q", msg)
	}
	x := jean.own(d.ID)
	var out struct{ Draft ownDraft }
	jean.must("DraftService/StopSharing", map[string]any{"draftId": d.ID, "attachmentId": x.Attachments[0].ID}, &out)
	if f := out.Draft.Attachments[0].Link; f.Available || f.EndedAt == "" {
		t.Errorf("stopped: %+v", f)
	}
	if n := files(t, dir); n != 0 {
		t.Errorf("%d files stay behind", n)
	}
	for _, u := range []string{link, link + "/download", w.base + "/f/WRONG"} {
		if resp, page := get(t, u); resp.StatusCode != 404 || !strings.Contains(string(page), "no longer here") {
			t.Errorf("%s: %d", u, resp.StatusCode)
		}
	}
	jean.must("DraftService/DeleteDraft", map[string]any{"id": d.ID, "version": x.Version}, nil)
}

// Whatever happens to a file's owner, draft or transfer, no bytes stay
// behind, and there is never more than the space allows.
func TestShareCleanup(t *testing.T) {
	w, dir, cfg, jean, box, s := sharing(t)
	data, _ := blob(2 << 20)

	// A size nobody knows before the file is there.
	out, _ := tool(t, s, "create_upload", map[string]any{"name": "a.bin"})
	_, token, _ := strings.Cut(fmt.Sprint(out["browser_url"]), "#")
	if code, answer := put(t, w, token, io.MultiReader(bytes.NewReader(data))); code != 413 || !strings.Contains(fmt.Sprint(answer["error"]), "Content-Length") {
		t.Errorf("without a length: %d %v", code, answer)
	}
	// Broken off in the middle: the file goes, and the token stays good.
	c, err := net.Dial("tcp", strings.TrimPrefix(w.base, "http://"))
	if err != nil {
		t.Fatal(err)
	}
	fmt.Fprintf(c, "PUT /upload HTTP/1.1\r\nHost: x\r\nX-Upload-Token: %s\r\nContent-Length: %d\r\n\r\nhalf", token, len(data))
	w.until("the transfer takes its room", fmt.Sprintf(`SELECT count(*) = 1 FROM uploads WHERE file IS NOT NULL AND reserved = %d`, len(data)))
	c.Close()
	w.until("the ticket is open again", `SELECT count(*) = 1 FROM uploads WHERE state = 'open' AND file IS NULL AND reserved = 0`)
	for i := 0; files(t, dir) > 0; i++ {
		if i == 100 {
			t.Fatal("a broken transfer leaves its file")
		}
		time.Sleep(10 * time.Millisecond)
	}

	// Room for three more files; ten come at once.
	w.sql(`UPDATE uploads SET state = 'receiving', receiving_since = now(), file = id, reserved = $1`, int64(2<<30-3*len(data)))
	tokens := make([]string, 10)
	for i := range tokens {
		out, msg := tool(t, s, "create_upload", map[string]any{"name": "a.bin"})
		if msg != "" {
			t.Fatal(msg)
		}
		_, tokens[i], _ = strings.Cut(fmt.Sprint(out["browser_url"]), "#")
	}
	var stored, refused atomic.Int32
	done := make(chan bool)
	for _, token := range tokens {
		go func() {
			defer func() { done <- true }()
			switch code, answer := put(t, w, token, bytes.NewReader(data)); {
			case code == 201:
				stored.Add(1)
			case code == 507 && strings.Contains(fmt.Sprint(answer["error"]), "2 GB together"):
				refused.Add(1)
			default:
				t.Errorf("%d %v", code, answer)
			}
		}()
	}
	for range tokens {
		<-done
	}
	if stored.Load() != 3 || refused.Load() != 7 || files(t, dir) != 3 {
		t.Errorf("%d stored, %d refused, %d files", stored.Load(), refused.Load(), files(t, dir))
	}
	if _, msg := tool(t, s, "create_upload", map[string]any{"name": "a.bin", "size": len(data)}); !strings.Contains(msg, "no room") {
		t.Errorf("announced when full: %q", msg)
	}
	w.sql(`DELETE FROM uploads`)

	links := func(d draft) string { return jean.own(d.ID).Attachments[0].Link.URL }
	status := func(url string) int { resp, _ := get(t, url); return resp.StatusCode }
	kept := withFile(t, w, s, box, "kept.bin", "x", data)
	expired := withFile(t, w, s, box, "expired.bin", "x", data)
	deleted := withFile(t, w, s, box, "deleted.bin", "x", data)
	detached := withFile(t, w, s, box, "detached.bin", "x", data)
	all := []string{links(kept), links(expired), links(deleted), links(detached)}

	w.sql(`UPDATE shared_files SET expires_at = now() - interval '2 minutes' WHERE name = 'expired.bin'`)
	if _, msg := draftOf(t, s, "send_draft", map[string]any{"draft_id": expired.ID, "version": expired.Version}); !strings.Contains(msg, "attach it again") {
		t.Errorf("send with an expired file: %q", msg)
	}
	if _, msg := tool(t, s, "delete_draft", map[string]any{"draft_id": deleted.ID, "version": deleted.Version}); msg != "" {
		t.Error(msg)
	}
	if _, msg := tool(t, s, "remove_attachment", map[string]any{"draft_id": detached.ID, "version": detached.Version, "attachment_id": jean.own(detached.ID).Attachments[0].ID}); msg != "" {
		t.Error(msg)
	}
	hctx, cancel := context.WithCancel(ctx)
	defer cancel()
	go server.Housekeeping(hctx, cfg, w.db)
	for i := 0; files(t, dir) > 1; i++ {
		if i == 200 {
			t.Fatalf("%d files, want 1", files(t, dir))
		}
		time.Sleep(10 * time.Millisecond)
	}
	for i, want := range []int{200, 404, 404, 404} {
		if got := status(all[i] + "/download"); got != want {
			t.Errorf("link %d: %d, want %d", i, got, want)
		}
	}
	w.sql(`UPDATE accounts SET disabled_at = now()`)
	if got := status(all[0]); got != 404 {
		t.Errorf("a disabled account shares: %d", got)
	}
}
