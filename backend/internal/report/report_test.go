package report

import (
	"context"
	"testing"
	"time"
	"uuid"

	"mailgate/internal/kernel"
)

type inbox struct {
	r    Report
	m    Meta
	info map[string]string
}

func (i *inbox) Submit(_ context.Context, r Report, m Meta) (Ticket, error) {
	i.r, i.m = r, m
	return Ticket{ID: "t1", Number: 1}, nil
}

func (i *inbox) Updates(context.Context, int64) ([]Update, int64, error) { return nil, 0, nil }

func (i *inbox) SubmitUp(_ context.Context, r Report, m Meta, info map[string]string) (Ticket, error) {
	i.r, i.m, i.info = r, m, info
	return Ticket{ID: "t2", Number: 2}, nil
}

type up struct{ *inbox }

func (u up) Submit(ctx context.Context, r Report, m Meta, info map[string]string) (Ticket, error) {
	return u.SubmitUp(ctx, r, m, info)
}
func (u up) States(context.Context, []string) ([]State, error) { return nil, nil }

func TestTargets(t *testing.T) {
	op, author := &inbox{}, &inbox{}
	s := &Service{Inbox: op, Upstream: up{author}, Now: func() time.Time { return time.Now() }, NewID: uuid.NewV7,
		UpstreamSettings: UpstreamSettings{Reporters: Admins, Info: map[Info]string{InfoVersion: "1.0", InfoInstance: ""}}}
	user, admin := kernel.Actor{ID: uuid.NewV7()}, kernel.Actor{ID: uuid.NewV7(), Admin: true}
	agent := kernel.Actor{ID: user.ID, Connection: uuid.NewV7()}
	if got := s.Targets(user); len(got) != 1 || got[0] != Operator {
		t.Errorf("user: %v", got)
	}
	if got := s.Targets(admin); len(got) != 2 {
		t.Errorf("admin: %v", got)
	}
	if got := s.Targets(agent); len(got) != 0 {
		t.Errorf("agent: %v", got)
	}
	r := Report{Kind: Bug, Title: "x", Text: "y", Contact: "Jean"}
	if _, err := s.Submit(context.Background(), user, Author, r, "UA"); !kernel.Is(err, kernel.Forbidden) {
		t.Errorf("user to author: %v", err)
	}
	if _, err := s.Submit(context.Background(), admin, Author, r, "UA"); err != nil {
		t.Fatal(err)
	}
	if author.r.Contact != "" || author.m.Reporter != uuid.Nil() || author.m.Browser != "" || len(author.info) != 1 || author.info["version"] != "1.0" {
		t.Errorf("to the author only the report and the chosen info: %+v %+v %v", author.r, author.m, author.info)
	}
	s.UpstreamSettings.Reporters = Users
	if got := s.Targets(user); len(got) != 2 {
		t.Errorf("users allowed: %v", got)
	}
}
