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
	"strconv"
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

var kinds = map[report.Kind]string{report.Bug: "KIND_BUG", report.Idea: "KIND_IDEA", report.Question: "KIND_QUESTION", report.Note: "KIND_NOTE"}

type submit struct {
	RequestID  string              `json:"requestId"`
	Kind       string              `json:"kind"`
	Source     string              `json:"source"`
	Title      string              `json:"title"`
	Text       string              `json:"text"`
	Reporter   map[string]string   `json:"reporter,omitempty"`
	Client     string              `json:"client"`
	AppVersion string              `json:"appVersion,omitempty"`
	Page       string              `json:"page,omitempty"`
	Browser    string              `json:"browser,omitempty"`
	Context    []map[string]string `json:"context,omitempty"`
}

// Submit sends one report.
func (c *Client) Submit(ctx context.Context, r report.Report, m report.Meta) (report.Ticket, error) {
	reporter := map[string]string{"ref": m.Reporter.String()}
	if r.Contact != "" {
		reporter["name"] = r.Contact
	}
	source, client := "SOURCE_PERSON", "mailgate/web"
	if m.Agent {
		source, client = "SOURCE_AGENT", "mailgate/mcp"
	}
	var about []map[string]string
	if r.Tool != "" {
		about = append(about, map[string]string{"name": "tool", "value": r.Tool})
	}
	body, _ := json.Marshal(submit{
		RequestID: m.RequestID, Kind: kinds[r.Kind], Source: source, Title: r.Title, Text: r.Text,
		Reporter: reporter, Client: client, AppVersion: m.AppVersion, Page: r.Page, Browser: m.Browser, Context: about,
	})
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, c.URL+"/postgate.v1.ReportService/SubmitReport", bytes.NewReader(body))
	if err != nil {
		return report.Ticket{}, err
	}
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("Authorization", "Bearer "+c.key)
	resp, err := c.HTTP.Do(req)
	if err != nil {
		return report.Ticket{}, kernel.Fail(kernel.Precondition, "the report inbox cannot be reached; try again later")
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
			return report.Ticket{}, kernel.Fail(kernel.Invalid, "%s", e.Message)
		case "resource_exhausted":
			return report.Ticket{}, kernel.Fail(kernel.Exhausted, "the report inbox takes no more reports today")
		}
		return report.Ticket{}, fmt.Errorf("postgate answered %d %s", resp.StatusCode, e.Code)
	}
	var out struct {
		TicketID string `json:"ticketId"`
		Number   int    `json:"number"`
	}
	if err := json.Unmarshal(raw, &out); err != nil {
		return report.Ticket{}, err
	}
	return report.Ticket{ID: out.TicketID, Number: out.Number}, nil
}

var statuses = map[string]report.Status{
	"STATUS_NEW": report.StatusNew, "STATUS_OPEN": report.StatusOpen,
	"STATUS_DONE": report.StatusDone, "STATUS_DECLINED": report.StatusDeclined,
}

type update struct {
	Seq       string `json:"seq"`
	Kind      string `json:"kind"`
	TicketID  string `json:"ticketId"`
	Text      string `json:"text"`
	Status    string `json:"status"`
	IssueURL  string `json:"issueUrl"`
	Author    string `json:"author"`
	CreatedAt string `json:"createdAt"`
}

// Updates reads the tool's feed after a cursor (PullUpdates).
func (c *Client) Updates(ctx context.Context, after int64) ([]report.Update, int64, error) {
	body, _ := json.Marshal(map[string]any{"after": strconv.FormatInt(after, 10), "limit": 200})
	var out struct {
		Updates []update `json:"updates"`
		Cursor  string   `json:"cursor"`
	}
	if err := c.call(ctx, "/postgate.v1.ReportService/PullUpdates", body, &out); err != nil {
		return nil, after, err
	}
	next := after
	if out.Cursor != "" {
		n, err := strconv.ParseInt(out.Cursor, 10, 64)
		if err != nil {
			return nil, after, err
		}
		next = n
	}
	list := make([]report.Update, 0, len(out.Updates))
	for _, u := range out.Updates {
		r := report.Update{TicketID: u.TicketID, Status: statuses[u.Status], IssueURL: u.IssueURL}
		switch u.Kind {
		case "UPDATE_KIND_REPLY":
			at, _ := time.Parse(time.RFC3339Nano, u.CreatedAt)
			r.Reply = &report.Reply{Text: u.Text, Author: u.Author, At: at}
		case "UPDATE_KIND_DELETED":
			r.Status = report.StatusDeleted
		}
		list = append(list, r)
	}
	return list, next, nil
}

func (c *Client) call(ctx context.Context, path string, body []byte, out any) error {
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, c.URL+path, bytes.NewReader(body))
	if err != nil {
		return err
	}
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("Authorization", "Bearer "+c.key)
	resp, err := c.HTTP.Do(req)
	if err != nil {
		return err
	}
	defer resp.Body.Close()
	raw, _ := io.ReadAll(io.LimitReader(resp.Body, 8<<20))
	if resp.StatusCode != http.StatusOK {
		return fmt.Errorf("postgate answered %d to %s", resp.StatusCode, path)
	}
	return json.Unmarshal(raw, out)
}
