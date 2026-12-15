package pg_test

import (
	"context"
	"testing"
	"time"
	"uuid"

	"mailgate/internal/kernel"
	"mailgate/internal/platform/testdb"
	"mailgate/internal/report"
	"mailgate/internal/report/pg"
)

func TestReports(t *testing.T) {
	db := testdb.New(t)
	ctx := context.Background()
	now := time.Date(2026, 12, 15, 12, 0, 0, 0, time.UTC)
	owner := func() kernel.Actor {
		id := uuid.NewV7()
		if _, err := db.Exec(ctx, `INSERT INTO accounts (id, email, name, password_hash, is_admin, created_at) VALUES ($1, $2, 'A', '', false, $3)`, id, id.String()+"@x.test", now); err != nil {
			t.Fatal(err)
		}
		return kernel.Actor{ID: id}
	}
	a, b := owner(), owner()
	s := pg.NewReports(db)
	if err := s.Insert(ctx, report.Sent{ID: uuid.NewV7(), AccountID: a.ID, Target: report.Operator, TicketID: "t1", Number: 7, Title: "Export fails", Status: report.StatusNew, CreatedAt: now, UpdatedAt: now}); err != nil {
		t.Fatal(err)
	}
	reply := report.Reply{Text: "Fixed in 1.4", Author: "Jean", At: now}
	acc, fresh, err := s.Apply(ctx, report.Operator, "t1", report.StatusDone, "", []report.Reply{reply}, now)
	if err != nil || acc != a.ID || !fresh {
		t.Fatalf("apply: %v %v %v", acc, fresh, err)
	}
	if _, fresh, _ := s.Apply(ctx, report.Operator, "t1", "", "", []report.Reply{reply}, now); fresh {
		t.Error("the same reply twice is not new")
	}
	if acc, _, err := s.Apply(ctx, report.Author, "t1", report.StatusOpen, "", nil, now); err != nil || acc != uuid.Nil() {
		t.Errorf("another target's ticket is unknown: %v %v", acc, err)
	}
	list, err := s.List(ctx, a)
	if err != nil || len(list) != 1 || list[0].Status != report.StatusDone || len(list[0].Replies) != 1 {
		t.Fatalf("list: %+v %v", list, err)
	}
	if other, _ := s.List(ctx, b); len(other) != 0 {
		t.Error("another account sees nothing")
	}
	if open, _ := s.Open(ctx, report.Operator); len(open) != 0 {
		t.Error("a done report is not open")
	}
	if c, _ := s.Cursor(ctx); c != 0 {
		t.Error("cursor starts at 0")
	}
	_ = s.SaveCursor(ctx, 42)
	if c, _ := s.Cursor(ctx); c != 42 {
		t.Errorf("cursor: %d", c)
	}
}
