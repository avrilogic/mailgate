// Package postgate submits reports to a postgate server
// (postgate.v1.ReportService/SubmitReport, Connect with JSON). Only the one
// call mailgate needs, so mailgate builds without further modules.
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

// Client implements report.Inbox.
type Client struct {
	URL  string
	key  string
	HTTP *http.Client
}

var _ report.Inbox = (*Client)(nil)

// New returns a client; key is the tool's API key (pgk_…).
func New(url, key string) *Client {
	return &Client{URL: strings.TrimRight(url, "/"), key: key, HTTP: &http.Client{Timeout: 20 * time.Second}}
}

var kinds = map[report.Kind]string{report.Bug: "KIND_BUG", report.Idea: "KIND_IDEA", report.Question: "KIND_QUESTION"}

type submit struct {
	RequestID  string            `json:"requestId"`
	Kind       string            `json:"kind"`
	Source     string            `json:"source"`
	Title      string            `json:"title"`
	Text       string            `json:"text"`
	Reporter   map[string]string `json:"reporter,omitempty"`
	Client     string            `json:"client"`
	AppVersion string            `json:"appVersion,omitempty"`
	Page       string            `json:"page,omitempty"`
	Browser    string            `json:"browser,omitempty"`
}

// Submit sends one report.
func (c *Client) Submit(ctx context.Context, r report.Report, m report.Meta) (int, error) {
	reporter := map[string]string{"ref": m.Reporter.String()}
	if r.Contact != "" {
		reporter["name"] = r.Contact
	}
	body, _ := json.Marshal(submit{
		RequestID: m.RequestID, Kind: kinds[r.Kind], Source: "SOURCE_PERSON", Title: r.Title, Text: r.Text,
		Reporter: reporter, Client: "mailgate/web", AppVersion: m.AppVersion, Page: r.Page, Browser: m.Browser,
	})
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, c.URL+"/postgate.v1.ReportService/SubmitReport", bytes.NewReader(body))
	if err != nil {
		return 0, err
	}
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("Authorization", "Bearer "+c.key)
	resp, err := c.HTTP.Do(req)
	if err != nil {
		return 0, kernel.Fail(kernel.Precondition, "the report inbox cannot be reached; try again later")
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
			return 0, kernel.Fail(kernel.Exhausted, "the report inbox takes no more reports today")
		}
		return 0, fmt.Errorf("postgate answered %d %s", resp.StatusCode, e.Code)
	}
	var out struct {
		Number int `json:"number"`
	}
	if err := json.Unmarshal(raw, &out); err != nil {
		return 0, err
	}
	return out.Number, nil
}
