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
func (o *Outpost) Submit(ctx context.Context, r report.Report, m report.Meta, info map[string]string) (report.Ticket, error) {
	body, _ := json.Marshal(outpostSubmit{
		App: App, AppKey: o.AppKey, InstallationID: o.Installation, RequestID: m.RequestID,
		Kind: kinds[r.Kind], Title: r.Title, Text: r.Text, AppVersion: m.AppVersion, Page: r.Page, Info: info,
	})
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, o.URL+"/postgate.v1.OutpostService/SubmitReport", bytes.NewReader(body))
	if err != nil {
		return report.Ticket{}, err
	}
	req.Header.Set("Content-Type", "application/json")
	resp, err := o.HTTP.Do(req)
	if err != nil {
		return report.Ticket{}, kernel.Fail(kernel.Precondition, "the author's report inbox cannot be reached; try again later")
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
			return report.Ticket{}, kernel.Fail(kernel.Exhausted, "the author takes no more reports from this installation for now: %s", e.Message)
		case "failed_precondition", "permission_denied", "unauthenticated":
			return report.Ticket{}, kernel.Fail(kernel.Precondition, "the author takes no reports from this installation right now")
		}
		return report.Ticket{}, fmt.Errorf("outpost answered %d %s", resp.StatusCode, e.Code)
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

// States asks the outpost for the state of this installation's tickets.
func (o *Outpost) States(ctx context.Context, ticketIDs []string) ([]report.State, error) {
	body, _ := json.Marshal(map[string]any{"app": App, "appKey": o.AppKey, "installationId": o.Installation, "ticketIds": ticketIDs})
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, o.URL+"/postgate.v1.OutpostService/GetReports", bytes.NewReader(body))
	if err != nil {
		return nil, err
	}
	req.Header.Set("Content-Type", "application/json")
	resp, err := o.HTTP.Do(req)
	if err != nil {
		return nil, err
	}
	defer resp.Body.Close()
	raw, _ := io.ReadAll(io.LimitReader(resp.Body, 8<<20))
	if resp.StatusCode != http.StatusOK {
		return nil, fmt.Errorf("outpost answered %d", resp.StatusCode)
	}
	var out struct {
		Reports []struct {
			TicketID string `json:"ticketId"`
			Status   string `json:"status"`
			IssueURL string `json:"issueUrl"`
			Replies  []struct {
				Text string `json:"text"`
				At   string `json:"at"`
			} `json:"replies"`
		} `json:"reports"`
	}
	if err := json.Unmarshal(raw, &out); err != nil {
		return nil, err
	}
	states := make([]report.State, 0, len(out.Reports))
	for _, r := range out.Reports {
		st := report.State{TicketID: r.TicketID, Status: statuses[r.Status], IssueURL: r.IssueURL}
		for _, p := range r.Replies {
			at, _ := time.Parse(time.RFC3339Nano, p.At)
			st.Replies = append(st.Replies, report.Reply{Text: p.Text, Author: "author", At: at})
		}
		states = append(states, st)
	}
	return states, nil
}
