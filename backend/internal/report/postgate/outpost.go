package postgate

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"strings"
	"time"

	"mailgate/internal/kernel"
	"mailgate/internal/report"
)

// App is mailgate's name at the author's outpost.
const App = "mailgate"

// Outpost implements report.Upstream: the author's postgate, called
// without an account (postgate.v1.OutpostService/SubmitReport).
type Outpost struct {
	URL          string
	AppKey       string
	Installation string
	HTTP         *http.Client
}

var _ report.Upstream = (*Outpost)(nil)

// NewOutpost returns a client.
func NewOutpost(url, appKey, installation string) *Outpost {
	return &Outpost{URL: strings.TrimRight(url, "/"), AppKey: appKey, Installation: installation, HTTP: &http.Client{Timeout: 20 * time.Second}}
}

type outpostSubmit struct {
	App            string            `json:"app"`
	AppKey         string            `json:"appKey"`
	InstallationID string            `json:"installationId"`
	RequestID      string            `json:"requestId"`
	Kind           string            `json:"kind"`
	Title          string            `json:"title"`
	Text           string            `json:"text"`
	AppVersion     string            `json:"appVersion,omitempty"`
	Page           string            `json:"page,omitempty"`
	Info           map[string]string `json:"info,omitempty"`
}

// Submit sends one report to the author.
func (o *Outpost) Submit(ctx context.Context, r report.Report, m report.Meta, info map[string]string) (int, error) {
	body, _ := json.Marshal(outpostSubmit{
		App: App, AppKey: o.AppKey, InstallationID: o.Installation, RequestID: m.RequestID,
		Kind: kinds[r.Kind], Title: r.Title, Text: r.Text, AppVersion: m.AppVersion, Page: r.Page, Info: info,
	})
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, o.URL+"/postgate.v1.OutpostService/SubmitReport", bytes.NewReader(body))
	if err != nil {
		return 0, err
	}
	req.Header.Set("Content-Type", "application/json")
	resp, err := o.HTTP.Do(req)
	if err != nil {
		return 0, kernel.Fail(kernel.Precondition, "the author's report inbox cannot be reached; try again later")
	}
	defer resp.Body.Close()
	raw, _ := io.ReadAll(io.LimitReader(resp.Body, 64<<10))
	if resp.StatusCode != http.StatusOK {
		var e struct {
			Code    string `json:"code"`
			Message string `json:"message"`
		}
		_ = json.Unmarshal(raw, &e)
		switch e.Code {
		case "invalid_argument":
			return 0, kernel.Fail(kernel.Invalid, "%s", e.Message)
		case "resource_exhausted":
			return 0, kernel.Fail(kernel.Exhausted, "the author takes no more reports from this installation for now: %s", e.Message)
		case "failed_precondition", "permission_denied", "unauthenticated":
			return 0, kernel.Fail(kernel.Precondition, "the author takes no reports from this installation right now")
		}
		return 0, fmt.Errorf("outpost answered %d %s", resp.StatusCode, e.Code)
	}
	var out struct {
		Number int `json:"number"`
	}
	if err := json.Unmarshal(raw, &out); err != nil {
		return 0, err
	}
	return out.Number, nil
}
