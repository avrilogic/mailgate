package web

import (
	_ "embed"
	"fmt"
	"log/slog"
	"mime"
	"net/http"
	"time"

	"mailgate/internal/kernel"
	"mailgate/internal/mail"
)

var (
	//go:embed file.html
	filePage string
	//go:embed gone.html
	gonePage string
)

// Links serves the files that are too large for a mail: /f/<token> is the
// page a mail leads to, /f/<token>/download the file itself. Programs that
// open every link of a mail so download nothing.
type Links struct{ Service *mail.Service }

func private(w http.ResponseWriter) {
	w.Header().Set("Cache-Control", "private, no-cache")
	w.Header().Set("X-Robots-Tag", "noindex")
}

func refuse(w http.ResponseWriter, err error) {
	if kernel.Is(err, kernel.NotFound) {
		writePage(w, http.StatusNotFound, gonePage, "title", "This file is no longer here",
			"text", "Files are kept for a limited time. Ask whoever sent you the link to send it again.")
		return
	}
	slog.Error("serving a file failed", "err", err)
	writePage(w, http.StatusInternalServerError, gonePage, "title", "That did not work", "text", "Try again later.")
}

// Show writes the page of a file.
func (h Links) Show(w http.ResponseWriter, r *http.Request) {
	private(w)
	token := r.PathValue("token")
	f, err := h.Service.LinkedFile(r.Context(), token)
	if err != nil {
		refuse(w, err)
		return
	}
	writePage(w, http.StatusOK, filePage, "name", f.Name, "size", mail.Size(f.Size), "day", f.LastDay().Format("2 January 2006"), "href", "/f/"+token+"/download")
}

// Download sends the file, or the part of it that is asked for.
func (h Links) Download(w http.ResponseWriter, r *http.Request) {
	private(w)
	token := r.PathValue("token")
	f, body, err := h.Service.OpenLinkedFile(r.Context(), token)
	if err != nil {
		refuse(w, err)
		return
	}
	defer body.Close()
	head := w.Header()
	// It came from a stranger to us: the browser saves it and never shows
	// it as a page of this address.
	head.Set("Content-Type", "application/octet-stream")
	head.Set("Content-Disposition", mime.FormatMediaType("attachment", map[string]string{"filename": f.Name}))
	head.Set("Content-Security-Policy", "sandbox; default-src 'none'")
	// With it a browser goes on with a download only if it is the same file.
	head.Set("ETag", `"`+f.SHA256+`"`)
	// nginx would take the whole file at once and pass it on in its own
	// time; then nobody would know how much arrived.
	head.Set("X-Accel-Buffering", "no")
	out := &counted{ResponseWriter: w, conn: http.NewResponseController(w)}
	http.ServeContent(out, r, "", time.Time{}, body)
	// The connection may serve another request, without this deadline.
	_ = out.conn.SetWriteDeadline(time.Time{})
	if out.sent > 0 && out.status < 300 {
		h.Service.SentLinkedFile(r.Context(), token, out.sent, out.toEnd(f.Size))
	}
}

// counted counts the bytes of an answer and gives up on a reader that takes
// none.
type counted struct {
	http.ResponseWriter
	conn   *http.ResponseController
	status int
	sent   int64
}

func (c *counted) WriteHeader(status int) {
	c.status = status
	c.ResponseWriter.WriteHeader(status)
}

func (c *counted) Write(b []byte) (int, error) {
	_ = c.conn.SetWriteDeadline(time.Now().Add(silence))
	n, err := c.ResponseWriter.Write(b)
	c.sent += int64(n)
	return n, err
}

// toEnd tells whether the answer went out completely and ended with the
// file's last byte. Answers with several parts do not count.
func (c *counted) toEnd(size int64) bool {
	if c.status == http.StatusOK {
		return c.sent == size
	}
	var from, to, all int64
	_, err := fmt.Sscanf(c.Header().Get("Content-Range"), "bytes %d-%d/%d", &from, &to, &all)
	return err == nil && to == size-1 && c.sent == to-from+1
}
