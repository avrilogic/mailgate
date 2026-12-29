// Package web moves files over plain HTTP, past MCP. An agent sends one with
// curl, a person picks one on a small page; a one-time token from the tool
// create_upload is the right to do so. Whoever got a mail with a link
// downloads its file. There is no session and no cookie.
package web

import (
	"crypto/rand"
	_ "embed"
	"encoding/json"
	"errors"
	"fmt"
	"html"
	"io"
	"log/slog"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"time"

	"mailgate/internal/kernel"
	"mailgate/internal/mail"
)

const (
	// TokenHeader carries the token. It never stands in an address that a
	// server or proxy would log.
	TokenHeader = "X-Upload-Token"
	// nameHeader is the percent-encoded name of a file a person picked.
	nameHeader = "X-Upload-Name"
)

var (
	//go:embed upload.html
	uploadPage string
	//go:embed page.css
	style string
)

// Handler serves /upload.
type Handler struct{ Service *mail.Service }

// ServeHTTP shows the page or takes a file.
func (h Handler) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("Cache-Control", "no-store")
	switch r.Method {
	case http.MethodPut:
		h.put(w, r)
	case http.MethodGet, http.MethodHead:
		h.show(w, r)
	default:
		w.Header().Set("Allow", "GET, HEAD, PUT")
		answer(w, http.StatusMethodNotAllowed, map[string]any{"error": "use PUT to send a file"})
	}
}

// writePage writes a page with its {{values}} filled in. Script and style are
// inline and run by a nonce, so nothing is loaded from anywhere.
func writePage(w http.ResponseWriter, status int, page string, values ...string) {
	nonce := rand.Text()
	w.Header().Set("Content-Type", "text/html; charset=utf-8")
	w.Header().Set("Referrer-Policy", "no-referrer")
	w.Header().Set("Content-Security-Policy", fmt.Sprintf("default-src 'none'; script-src 'nonce-%[1]s'; style-src 'nonce-%[1]s'; "+
		"connect-src 'self'; img-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'", nonce))
	w.WriteHeader(status)
	fill := []string{"{{nonce}}", nonce, "{{style}}", style}
	for i := 0; i < len(values); i += 2 {
		fill = append(fill, "{{"+values[i]+"}}", html.EscapeString(values[i+1]))
	}
	_, _ = strings.NewReplacer(fill...).WriteString(w, page)
}

func (h Handler) show(w http.ResponseWriter, r *http.Request) {
	limits, err := h.Service.Operator.Limits(r.Context())
	if err != nil {
		slog.Error("reading the limits failed", "err", err)
		http.Error(w, "internal error; try again later", http.StatusInternalServerError)
		return
	}
	most := limits.Largest()
	writePage(w, http.StatusOK, uploadPage, "max", strconv.FormatInt(most, 10), "maxText", mail.Size(most))
}

// silence is how long a connection may move nothing. A large file takes as
// long as it takes.
const silence = 2 * time.Minute

// patient reads a body that may take long, as long as it keeps coming.
type patient struct {
	body io.Reader
	conn *http.ResponseController
}

func (p patient) Read(b []byte) (int, error) {
	// Not every connection has deadlines (tests).
	_ = p.conn.SetReadDeadline(time.Now().Add(silence))
	return p.body.Read(b)
}

func (h Handler) put(w http.ResponseWriter, r *http.Request) {
	in := mail.Incoming{Size: r.ContentLength}
	if name := r.Header.Get(nameHeader); name != "" {
		var err error
		if in.Name, err = url.PathUnescape(name); err != nil {
			answer(w, http.StatusUnprocessableEntity, map[string]any{"error": nameHeader + " must be percent-encoded"})
			return
		}
		in.Type = r.Header.Get("Content-Type")
	}
	u, err := h.Service.ReceiveUpload(r.Context(), r.Header.Get(TokenHeader), in, patient{r.Body, http.NewResponseController(w)})
	if err != nil {
		status, text := refusal(err)
		answer(w, status, map[string]any{"error": text})
		return
	}
	answer(w, http.StatusCreated, map[string]any{"upload_id": u.ID.String(), "name": u.Name, "size": u.Size, "sha256": u.SHA256})
}

func refusal(err error) (int, string) {
	if _, ok := errors.AsType[*mail.TooLarge](err); ok {
		return http.StatusRequestEntityTooLarge, err.Error()
	}
	switch {
	case errors.Is(err, mail.ErrCut):
		return http.StatusBadRequest, err.Error()
	case kernel.Is(err, kernel.NotFound):
		return http.StatusNotFound, err.Error()
	case kernel.Is(err, kernel.Precondition), kernel.Is(err, kernel.Conflict):
		return http.StatusConflict, err.Error()
	case kernel.Is(err, kernel.Invalid):
		return http.StatusUnprocessableEntity, err.Error()
	case kernel.Is(err, kernel.Exhausted):
		return http.StatusInsufficientStorage, err.Error()
	}
	slog.Error("receiving an upload failed", "err", err)
	return http.StatusInternalServerError, "internal error; try again later"
}

func answer(w http.ResponseWriter, status int, v map[string]any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(v)
}
