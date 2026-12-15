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
	if err != nil || n != 42 {
		t.Fatalf("submit: %d %v", n, err)
	}
	if auth != "Bearer pgk_test" || got["kind"] != "KIND_IDEA" || got["source"] != "SOURCE_PERSON" || got["reporter"].(map[string]any)["ref"] != who.String() {
		t.Errorf("request: %s %v", auth, got)
	}
	if _, err := c.Submit(context.Background(), report.Report{Kind: report.Bug, Title: "limit", Text: "x"}, report.Meta{RequestID: "r2"}); !kernel.Is(err, kernel.Exhausted) {
		t.Errorf("limit: %v", err)
	}
}
