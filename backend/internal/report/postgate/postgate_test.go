package postgate

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"
	"uuid"

	"mailgate/internal/kernel"
	"mailgate/internal/report"
)

func TestSubmit(t *testing.T) {
	var got map[string]any
	var auth string
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		auth = r.Header.Get("Authorization")
		_ = json.NewDecoder(r.Body).Decode(&got)
		if got["title"] == "limit" {
			w.WriteHeader(http.StatusTooManyRequests)
			_, _ = w.Write([]byte(`{"code":"resource_exhausted","message":"daily limit"}`))
			return
		}
		_, _ = w.Write([]byte(`{"ticketId":"t1","number":42}`))
	}))
	defer srv.Close()
	c := New(srv.URL+"/", "pgk_test")
	who := uuid.NewV7()
	n, err := c.Submit(context.Background(), report.Report{Kind: report.Idea, Title: "Dark mode", Text: "please", Contact: "Jean"},
		report.Meta{RequestID: "r1", Reporter: who, AppVersion: "1.0"})
	if err != nil || n.Number != 42 || n.ID != "t1" {
		t.Fatalf("submit: %+v %v", n, err)
	}
	if auth != "Bearer pgk_test" || got["kind"] != "KIND_IDEA" || got["source"] != "SOURCE_PERSON" || got["reporter"].(map[string]any)["ref"] != who.String() {
		t.Errorf("request: %s %v", auth, got)
	}
	if _, err := c.Submit(context.Background(), report.Report{Kind: report.Note, Title: "Docs", Text: "x", Tool: "get_draft"},
		report.Meta{RequestID: "r3", Reporter: who, Agent: true}); err != nil {
		t.Fatal(err)
	}
	about, _ := json.Marshal(got["context"])
	if got["kind"] != "KIND_NOTE" || got["source"] != "SOURCE_AGENT" || got["client"] != "mailgate/mcp" || string(about) != `[{"name":"tool","value":"get_draft"}]` {
		t.Errorf("agent's request: %v", got)
	}
	if _, err := c.Submit(context.Background(), report.Report{Kind: report.Bug, Title: "limit", Text: "x"}, report.Meta{RequestID: "r2"}); !kernel.Is(err, kernel.Exhausted) {
		t.Errorf("limit: %v", err)
	}
}

func TestOutpost(t *testing.T) {
	var got map[string]any
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/postgate.v1.OutpostService/SubmitReport" || r.Header.Get("Authorization") != "" {
			t.Errorf("request: %s %q", r.URL.Path, r.Header.Get("Authorization"))
		}
		_ = json.NewDecoder(r.Body).Decode(&got)
		if got["title"] == "off" {
			w.WriteHeader(http.StatusBadRequest)
			_, _ = w.Write([]byte(`{"code":"failed_precondition","message":"the author takes no reports right now"}`))
			return
		}
		_, _ = w.Write([]byte(`{"ticketId":"t","number":7}`))
	}))
	defer srv.Close()
	o := NewOutpost(srv.URL, "pgo_test", "inst-0123456789abcdef")
	n, err := o.Submit(context.Background(), report.Report{Kind: report.Bug, Title: "Export fails", Text: "x"},
		report.Meta{RequestID: "r1", AppVersion: "1.2"}, map[string]string{"version": "1.2"})
	if err != nil || n.Number != 7 {
		t.Fatalf("submit: %+v %v", n, err)
	}
	if got["app"] != "mailgate" || got["appKey"] != "pgo_test" || got["installationId"] != "inst-0123456789abcdef" || got["reporter"] != nil {
		t.Errorf("body: %v", got)
	}
	if _, err := o.Submit(context.Background(), report.Report{Kind: report.Bug, Title: "off", Text: "x"}, report.Meta{RequestID: "r2"}, nil); !kernel.Is(err, kernel.Precondition) {
		t.Errorf("switched off: %v", err)
	}
}
