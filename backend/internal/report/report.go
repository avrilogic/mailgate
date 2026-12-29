// Package report sends "something is wrong / I have an idea" from people in
// the web app to the operator's postgate. It is optional: without postgate
// configured the web app shows no report button.
package report

import (
	"context"
	"log/slog"
	"slices"
	"strings"
	"sync"
	"time"
	"unicode/utf8"
	"uuid"

	"mailgate/internal/kernel"
)

// Kind of a report, as postgate knows them.
type Kind string

const (
	Bug      Kind = "bug"
	Idea     Kind = "idea"
	Question Kind = "question"
	// Note is an agent's: anything else, e.g. an unclear description.
	Note Kind = "note"
)

const (
	maxTitle   = 200
	maxText    = 20000
	maxPage    = 1000
	maxContact = 200
	perHour    = 10
)

// Report is what a person or an agent writes.
type Report struct {
	Kind    Kind
	Title   string
	Text    string
	Page    string
	Contact string
	// Tool is the MCP tool an agent's report is about.
	Tool string
}

// Meta is what mailgate adds.
type Meta struct {
	RequestID  string
	Reporter   uuid.UUID
	AppVersion string
	Browser    string
	// Agent: an agent wrote it, not the person.
	Agent bool
}

// Inbox is the operator's postgate.
type Inbox interface {
	Submit(ctx context.Context, r Report, m Meta) (Ticket, error)
	// Updates returns what happened to the tool's tickets after a cursor,
	// and the next cursor.
	Updates(ctx context.Context, after int64) ([]Update, int64, error)
}

// Ticket is what postgate answered.
type Ticket struct {
	ID     string
	Number int
}

// Status of a ticket in postgate.
type Status string

const (
	StatusNew      Status = "new"
	StatusOpen     Status = "open"
	StatusDone     Status = "done"
	StatusDeclined Status = "declined"
	StatusDeleted  Status = "deleted"
)

// Reply is an answer from the people behind postgate.
type Reply struct {
	Text   string
	Author string
	At     time.Time
}

// Update is one entry of the operator's feed.
type Update struct {
	TicketID string
	Status   Status // empty: unchanged
	IssueURL string
	Reply    *Reply
}

// State is a ticket as the author's outpost tells it.
type State struct {
	TicketID string
	Status   Status
	IssueURL string
	Replies  []Reply
}

// Sent is a report a person sent, as they see it under My reports.
type Sent struct {
	ID        uuid.UUID
	AccountID uuid.UUID
	Target    Target
	TicketID  string
	Number    int
	Title     string
	Status    Status
	IssueURL  string
	Replies   []Reply
	CreatedAt time.Time
	UpdatedAt time.Time
}

// Store keeps sent reports; List sees only the actor's.
type Store interface {
	Insert(ctx context.Context, s Sent) error
	List(ctx context.Context, actor kernel.Actor) ([]Sent, error)
	// Open lists the reports of a target that may still change.
	Open(ctx context.Context, target Target) ([]Sent, error)
	// Apply changes a report by its ticket; it returns the report's account
	// and whether a reply was new. Unknown tickets are no error.
	Apply(ctx context.Context, target Target, ticket string, status Status, issueURL string, replies []Reply, now time.Time) (account uuid.UUID, newReply bool, err error)
	Cursor(ctx context.Context) (int64, error)
	SaveCursor(ctx context.Context, cursor int64) error
}

// Audit records what happened. It never fails the action.
type Audit interface {
	Record(ctx context.Context, actor kernel.Actor, action string, mailbox uuid.UUID, object string, err error)
}

// Service checks and sends.
type Service struct {
	// Inbox is nil when no postgate of the operator is configured.
	Inbox Inbox
	// Upstream is nil unless the operator turned reports to the author on.
	Upstream         Upstream
	UpstreamSettings UpstreamSettings
	Version          string
	Now              kernel.Clock
	NewID            kernel.IDs

	// Store is optional: without it reports are sent but not followed.
	Store Store
	// Replied, if set, hears that a person's report got an answer.
	Replied func(account uuid.UUID, title string)
	// Audit, if set, records what agents report.
	Audit Audit

	mu   sync.Mutex
	sent map[uuid.UUID][]time.Time
}

// Targets are where this actor may send reports; none means no button.
func (s *Service) Targets(actor kernel.Actor) []Target {
	var t []Target
	if s.Inbox != nil && !actor.Agent() {
		t = append(t, Operator)
	}
	if s.Upstream != nil && !actor.Agent() && s.UpstreamSettings.mayReport(actor) {
		t = append(t, Author)
	}
	return t
}

func clean(r Report) (Report, error) {
	switch r.Kind {
	case Bug, Idea, Question, Note:
	default:
		return r, kernel.Fail(kernel.Invalid, "choose bug, idea or question")
	}
	r.Title = strings.Join(strings.Fields(r.Title), " ")
	r.Text = strings.TrimSpace(r.Text)
	if n := utf8.RuneCountInString(r.Title); n < 1 || n > maxTitle {
		return r, kernel.Fail(kernel.Invalid, "the title must have 1 to %d characters", maxTitle)
	}
	if n := utf8.RuneCountInString(r.Text); n < 1 || n > maxText {
		return r, kernel.Fail(kernel.Invalid, "the text must have 1 to %d characters", maxText)
	}
	if len(r.Page) > maxPage {
		r.Page = r.Page[:maxPage]
	}
	r.Contact = strings.TrimSpace(r.Contact)
	if utf8.RuneCountInString(r.Contact) > maxContact {
		return r, kernel.Fail(kernel.Invalid, "the contact may have at most %d characters", maxContact)
	}
	return r, nil
}

// allow keeps one person to perHour reports an hour.
func (s *Service) allow(who uuid.UUID, now time.Time) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.sent == nil {
		s.sent = map[uuid.UUID][]time.Time{}
	}
	recent := s.sent[who][:0]
	for _, t := range s.sent[who] {
		if now.Sub(t) < time.Hour {
			recent = append(recent, t)
		}
	}
	if len(recent) >= perHour {
		s.sent[who] = recent
		return false
	}
	s.sent[who] = append(recent, now)
	return true
}

// Submit sends a report of a signed-in person and returns its number.
func (s *Service) Submit(ctx context.Context, actor kernel.Actor, to Target, r Report, browser string) (int, error) {
	if to == "" {
		to = Operator
	}
	if !slices.Contains(s.Targets(actor), to) {
		if to == Author {
			return 0, kernel.Fail(kernel.Forbidden, "reports to the author of mailgate are not allowed for you on this installation")
		}
		return 0, kernel.Fail(kernel.Precondition, "reports are not set up on this server")
	}
	r, err := clean(r)
	if err != nil {
		return 0, err
	}
	if !s.allow(actor.ID, s.Now()) {
		return 0, kernel.Fail(kernel.Exhausted, "at most %d reports an hour; try again later", perHour)
	}
	if len(browser) > 500 {
		browser = browser[:500]
	}
	m := Meta{RequestID: s.NewID().String(), Reporter: actor.ID, AppVersion: s.Version, Browser: browser}
	if to == Author {
		// Nothing about the person goes to the author: no id, no browser.
		m.Reporter, m.Browser, r.Contact = uuid.Nil(), "", ""
		info := map[string]string{}
		for k, v := range s.UpstreamSettings.Info {
			if v != "" {
				info[string(k)] = v
			}
		}
		t, err := s.Upstream.Submit(ctx, r, m, info)
		return s.keep(ctx, actor, to, r, t, err)
	}
	t, err := s.Inbox.Submit(ctx, r, m)
	return s.keep(ctx, actor, to, r, t, err)
}

func (s *Service) keep(ctx context.Context, actor kernel.Actor, to Target, r Report, t Ticket, err error) (int, error) {
	if err != nil {
		return 0, err
	}
	if s.Store != nil && t.ID != "" {
		now := s.Now()
		if err := s.Store.Insert(context.WithoutCancel(ctx), Sent{
			ID: s.NewID(), AccountID: actor.ID, Target: to, TicketID: t.ID, Number: t.Number, Title: r.Title,
			Status: StatusNew, CreatedAt: now, UpdatedAt: now,
		}); err != nil {
			slog.Error("sent report not kept", "err", err)
		}
	}
	return t.Number, nil
}

// Mine lists the actor's reports, newest first.
func (s *Service) Mine(ctx context.Context, actor kernel.Actor) ([]Sent, error) {
	if s.Store == nil {
		return nil, nil
	}
	return s.Store.List(ctx, actor)
}

// Sync takes what happened in postgate since the last time: the operator's
// feed, and (author) the state of open reports at the author's outpost.
func (s *Service) Sync(ctx context.Context, author bool) error {
	if s.Store == nil {
		return nil
	}
	if s.Inbox != nil {
		cursor, err := s.Store.Cursor(ctx)
		if err != nil {
			return err
		}
		for {
			ups, next, err := s.Inbox.Updates(ctx, cursor)
			if err != nil {
				return err
			}
			for _, u := range ups {
				var replies []Reply
				if u.Reply != nil {
					replies = []Reply{*u.Reply}
				}
				s.apply(ctx, Operator, u.TicketID, u.Status, u.IssueURL, replies)
			}
			if next == cursor || len(ups) == 0 {
				break
			}
			cursor = next
			if err := s.Store.SaveCursor(ctx, cursor); err != nil {
				return err
			}
		}
	}
	if s.Upstream != nil && author {
		open, err := s.Store.Open(ctx, Author)
		if err != nil {
			return err
		}
		ids := make([]string, 0, len(open))
		for _, o := range open {
			ids = append(ids, o.TicketID)
		}
		for len(ids) > 0 {
			n := min(len(ids), 100)
			states, err := s.Upstream.States(ctx, ids[:n])
			if err != nil {
				return err
			}
			for _, st := range states {
				s.apply(ctx, Author, st.TicketID, st.Status, st.IssueURL, st.Replies)
			}
			ids = ids[n:]
		}
	}
	return nil
}

func (s *Service) apply(ctx context.Context, to Target, ticket string, status Status, issue string, replies []Reply) {
	account, fresh, err := s.Store.Apply(ctx, to, ticket, status, issue, replies, s.Now())
	if err != nil {
		slog.Error("report update not kept", "ticket", ticket, "err", err)
		return
	}
	if fresh && s.Replied != nil && account != uuid.Nil() {
		s.Replied(account, ticket)
	}
}
