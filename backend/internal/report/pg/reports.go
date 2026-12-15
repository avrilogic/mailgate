package pg

import (
	"context"
	"errors"
	"time"
	"uuid"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"

	"mailgate/internal/kernel"
	"mailgate/internal/report"
)

// Reports implements report.Store.
type Reports struct {
	db *pgxpool.Pool
	q  *Queries
}

var _ report.Store = Reports{}

// NewReports returns the store on the pool.
func NewReports(db *pgxpool.Pool) Reports { return Reports{db: db, q: New(db)} }

func restore(r Report) report.Sent {
	return report.Sent{
		ID: r.ID, AccountID: r.AccountID, Target: report.Target(r.Target), TicketID: r.TicketID, Number: int(r.Number),
		Title: r.Title, Status: report.Status(r.Status), IssueURL: r.IssueUrl, CreatedAt: r.CreatedAt, UpdatedAt: r.UpdatedAt,
	}
}

// Insert keeps a sent report.
func (s Reports) Insert(ctx context.Context, v report.Sent) error {
	return s.q.InsertReport(ctx, InsertReportParams{
		ID: v.ID, AccountID: v.AccountID, Target: string(v.Target), TicketID: v.TicketID, Number: int32(v.Number),
		Title: v.Title, Status: string(v.Status), IssueUrl: v.IssueURL, CreatedAt: v.CreatedAt, UpdatedAt: v.UpdatedAt,
	})
}

// List returns the actor's reports with their replies, newest first.
func (s Reports) List(ctx context.Context, actor kernel.Actor) ([]report.Sent, error) {
	rows, err := s.q.ListReports(ctx, actor.ID)
	if err != nil {
		return nil, err
	}
	replies, err := s.q.RepliesOf(ctx, actor.ID)
	if err != nil {
		return nil, err
	}
	by := map[uuid.UUID][]report.Reply{}
	for _, r := range replies {
		by[r.ReportID] = append(by[r.ReportID], report.Reply{Text: r.Text, Author: r.Author, At: r.At})
	}
	list := make([]report.Sent, len(rows))
	for i, r := range rows {
		list[i] = restore(r)
		list[i].Replies = by[r.ID]
	}
	return list, nil
}

// Open lists reports of a target that may still change.
func (s Reports) Open(ctx context.Context, target report.Target) ([]report.Sent, error) {
	rows, err := s.q.OpenReports(ctx, string(target))
	list := make([]report.Sent, len(rows))
	for i, r := range rows {
		list[i] = restore(r)
	}
	return list, err
}

// Apply notes a status, an issue link and replies of a ticket.
func (s Reports) Apply(ctx context.Context, target report.Target, ticket string, status report.Status, issue string, replies []report.Reply, now time.Time) (uuid.UUID, bool, error) {
	var account uuid.UUID
	fresh := false
	err := pgx.BeginFunc(ctx, s.db, func(tx pgx.Tx) error {
		q := s.q.WithTx(tx)
		r, err := q.ReportByTicket(ctx, ReportByTicketParams{Target: string(target), TicketID: ticket})
		if errors.Is(err, pgx.ErrNoRows) {
			return nil // sent before mailgate kept reports, or by someone else
		}
		if err != nil {
			return err
		}
		account = r.AccountID
		if status == "" {
			status = report.Status(r.Status)
		}
		if issue == "" {
			issue = r.IssueUrl
		}
		if string(status) != r.Status || issue != r.IssueUrl {
			if err := q.SetReportState(ctx, SetReportStateParams{ID: r.ID, Status: string(status), IssueUrl: issue, UpdatedAt: now}); err != nil {
				return err
			}
		}
		for _, p := range replies {
			at := p.At
			if at.IsZero() {
				at = now
			}
			n, err := q.InsertReply(ctx, InsertReplyParams{ReportID: r.ID, At: at, Text: p.Text, Author: p.Author})
			if err != nil {
				return err
			}
			fresh = fresh || n > 0
		}
		return nil
	})
	return account, fresh, err
}

// Cursor is where the operator's feed was read up to.
func (s Reports) Cursor(ctx context.Context) (int64, error) {
	c, err := s.q.GetCursor(ctx)
	if errors.Is(err, pgx.ErrNoRows) {
		return 0, nil
	}
	return c, err
}

// SaveCursor keeps it.
func (s Reports) SaveCursor(ctx context.Context, c int64) error { return s.q.SaveCursor(ctx, c) }
