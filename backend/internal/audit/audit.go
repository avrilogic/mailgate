// Package audit keeps the record of what agents and people did with mail:
// which connection, which action, which mailbox and object, and how it ended.
// It never keeps message bodies or secrets. A module that has something to
// record sees this one through a port of its own.
package audit

import (
	"context"
	"errors"
	"log/slog"
	"time"
	"unicode/utf8"
	"uuid"

	"mailgate/internal/kernel"
)

// Outcome of an action.
type Outcome string

const (
	OK      Outcome = "ok"
	Refused Outcome = "refused"
	Failed  Outcome = "error"
)

const maxDetail = 300

// Entry is one line of the record.
type Entry struct {
	ID        uuid.UUID
	AccountID uuid.UUID
	At        time.Time
	// Connection is zero when the person acted in the web app.
	Connection uuid.UUID
	Action     string
	// Mailbox is zero when the action is not about one mailbox.
	Mailbox uuid.UUID
	Object  string
	Outcome Outcome
	Detail  string
}

// Keep is how long entries are kept.
const Keep = 365 * 24 * time.Hour

// Store keeps entries; List sees only the actor's own.
type Store interface {
	Insert(ctx context.Context, e Entry) error
	// Prune deletes entries older than before and says how many.
	Prune(ctx context.Context, before time.Time) (int64, error)
	List(ctx context.Context, actor kernel.Actor, f Filter) ([]Entry, error)
}

// Filter selects a page, newest first.
type Filter struct {
	Connection uuid.UUID
	Mailbox    uuid.UUID
	Before     uuid.UUID
	Limit      int
}

// Service records and lists.
type Service struct {
	Store Store
	// Changed, if set, hears of every new entry.
	Changed func(account uuid.UUID)
	Now     kernel.Clock
	NewID   kernel.IDs
}

// Record writes one entry for the actor. A failure to record is logged and
// does not fail the action: the action already happened.
func (s *Service) Record(ctx context.Context, actor kernel.Actor, action string, mailbox uuid.UUID, object string, err error) {
	e := Entry{
		ID: s.NewID(), AccountID: actor.ID, At: s.Now(), Connection: actor.Connection,
		Action: action, Mailbox: mailbox, Object: object, Outcome: OK,
	}
	if err != nil {
		e.Outcome, e.Detail = Failed, "internal error"
		var ke *kernel.Error
		if errors.As(err, &ke) {
			e.Outcome, e.Detail = Refused, ke.Msg
		}
	}
	if utf8.RuneCountInString(e.Detail) > maxDetail {
		e.Detail = string([]rune(e.Detail)[:maxDetail])
	}
	if err := s.Store.Insert(context.WithoutCancel(ctx), e); err != nil {
		slog.Error("audit entry lost", "action", action, "err", err)
		return
	}
	if s.Changed != nil {
		s.Changed(actor.ID)
	}
}

const (
	defaultPage = 50
	maxPage     = 200
)

// List returns a page and the id the next page starts after.
func (s *Service) List(ctx context.Context, actor kernel.Actor, f Filter) ([]Entry, uuid.UUID, error) {
	if f.Limit < 0 || f.Limit > maxPage {
		return nil, uuid.Nil(), kernel.Fail(kernel.Invalid, "page size must be 1 to %d", maxPage)
	}
	if f.Limit == 0 {
		f.Limit = defaultPage
	}
	size := f.Limit
	f.Limit++
	rows, err := s.Store.List(ctx, actor, f)
	if err != nil || len(rows) <= size {
		return rows, uuid.Nil(), err
	}
	return rows[:size], rows[size-1].ID, nil
}

// Prune deletes what is older than Keep.
func (s *Service) Prune(ctx context.Context) (int64, error) {
	return s.Store.Prune(ctx, s.Now().Add(-Keep))
}
