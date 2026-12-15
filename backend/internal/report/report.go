// Package report sends "something is wrong / I have an idea" from people in
// the web app to the operator's postgate. It is optional: without postgate
// configured the web app shows no report button.
package report

import (
	"context"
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
)

const (
	maxTitle   = 200
	maxText    = 20000
	maxPage    = 1000
	maxContact = 200
	perHour    = 10
)

// Report is what a person writes.
type Report struct {
	Kind    Kind
	Title   string
	Text    string
	Page    string
	Contact string
}

// Meta is what mailgate adds.
type Meta struct {
	RequestID  string
	Reporter   uuid.UUID
	AppVersion string
	Browser    string
}

// Inbox is the operator's postgate.
type Inbox interface {
	Submit(ctx context.Context, r Report, m Meta) (number int, err error)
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
	case Bug, Idea, Question:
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
		return s.Upstream.Submit(ctx, r, m, info)
	}
	return s.Inbox.Submit(ctx, r, m)
}
