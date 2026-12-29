package report

import (
	"context"
	"strings"
	"testing"
	"time"
	"uuid"

	"mailgate/internal/kernel"
)

func TestSubmitFromAgent(t *testing.T) {
	op := &inbox{}
	s := &Service{Inbox: op, Now: func() time.Time { return time.Unix(0, 0) }, NewID: uuid.NewV7}
	agent := kernel.Actor{ID: uuid.NewV7(), Connection: uuid.NewV7()}
	submit := func(a kernel.Actor, r Report, id string) error {
		_, err := s.SubmitFromAgent(context.Background(), a, r, id)
		return err
	}
	draft := uuid.NewV7().String()
	r := Report{Kind: Bug, Title: "get_message fails", Tool: "get_message", Contact: "x", Page: "x",
		Text: "Draft " + draft + " from Anna <anna@friends.test>, token ABCDEFGHIJKLMNOPQRSTUVWXYZ, key pgk_" + strings.Repeat("a1", 20) + "."}
	if err := submit(agent, r, "1"); err != nil {
		t.Fatal(err)
	}
	if want := "Draft " + draft + " from Anna <[address removed]>, token [removed], key [removed]."; op.r.Text != want {
		t.Errorf("text:\n got %s\nwant %s", op.r.Text, want)
	}
	if !op.m.Agent || op.m.Reporter != agent.ID || op.r.Tool != "get_message" || op.r.Contact != "" || op.r.Page != "" {
		t.Errorf("report: %+v %+v", op.r, op.m)
	}

	// The same id again is the same request, somebody else's is not.
	first := op.m.RequestID
	_ = submit(agent, r, "1")
	if op.m.RequestID != first || len(first) != 64 {
		t.Errorf("retry: %s, %s", first, op.m.RequestID)
	}
	_ = submit(kernel.Actor{ID: uuid.NewV7(), Connection: uuid.NewV7()}, r, "1")
	if op.m.RequestID == first {
		t.Error("two people share a request id")
	}

	for name, bad := range map[string]Report{
		"kind": {Kind: Question, Title: "x", Text: "y"}, "title": {Kind: Bug, Text: "y"}, "text": {Kind: Bug, Title: "x"},
		"tool": {Kind: Bug, Title: "x", Text: "y", Tool: strings.Repeat("a b ", 50)},
	} {
		if err := submit(agent, bad, ""); !kernel.Is(err, kernel.Invalid) {
			t.Errorf("%s: %v", name, err)
		}
	}
	for range perHour - 2 {
		if err := submit(agent, r, ""); err != nil {
			t.Fatal(err)
		}
	}
	if err := submit(agent, r, ""); !kernel.Is(err, kernel.Exhausted) {
		t.Errorf("limit: %v", err)
	}
	// The person can still report.
	if _, err := s.Submit(context.Background(), kernel.Actor{ID: agent.ID}, Operator, Report{Kind: Bug, Title: "x", Text: "y"}, ""); err != nil {
		t.Errorf("the person after the agent's limit: %v", err)
	}
	if err := (&Service{Upstream: up{&inbox{}}}).fromAgentWithoutOperator(agent, r); !kernel.Is(err, kernel.Precondition) {
		t.Errorf("without an operator's inbox nothing goes to the author: %v", err)
	}
}

func (s *Service) fromAgentWithoutOperator(a kernel.Actor, r Report) error {
	_, err := s.SubmitFromAgent(context.Background(), a, r, "")
	return err
}
