package report

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"regexp"
	"strings"
	"unicode/utf8"
	"uuid"

	"mailgate/internal/kernel"
)

const (
	maxRequestID = 64
	maxTool      = 100
)

// FromAgents says whether agents may report. Their reports go to the
// operator only: an agent does not decide that something leaves the
// installation for the author.
func (s *Service) FromAgents() bool { return s.Inbox != nil }

// What has no place in a report although an agent may paste it: addresses,
// and strings that look like a key or token. Ids (36 characters) stay, they
// help to find the call.
var (
	address = regexp.MustCompile(`[^\s<>"'(),;:@]+@[^\s<>"'(),;:@]+\.[\p{L}]{2,}`)
	secret  = regexp.MustCompile(`\b[A-Z2-7]{26}\b|[A-Za-z0-9_+/-]{40,}={0,2}`)
)

func mask(text string) string {
	return secret.ReplaceAllString(address.ReplaceAllString(text, "[address removed]"), "[removed]")
}

// SubmitFromAgent sends an agent's report to the operator and returns its
// number. The same request id sends nothing twice.
func (s *Service) SubmitFromAgent(ctx context.Context, actor kernel.Actor, r Report, requestID string) (number int, err error) {
	if s.Audit != nil {
		defer func() { s.Audit.Record(ctx, actor, "report_issue", uuid.Nil(), strings.TrimSpace(r.Tool), err) }()
	}
	if !s.FromAgents() {
		return 0, kernel.Fail(kernel.Precondition, "reports are not set up on this server")
	}
	if r.Kind != Bug && r.Kind != Idea && r.Kind != Note {
		return 0, kernel.Fail(kernel.Invalid, "kind must be bug, idea or note")
	}
	r.Tool = strings.TrimSpace(r.Tool)
	if utf8.RuneCountInString(r.Tool) > maxTool {
		return 0, kernel.Fail(kernel.Invalid, "tool may have at most %d characters", maxTool)
	}
	requestID = strings.TrimSpace(requestID)
	if n := utf8.RuneCountInString(requestID); n > maxRequestID {
		return 0, kernel.Fail(kernel.Invalid, "request_id may have at most %d characters", maxRequestID)
	}
	r.Title, r.Text, r.Tool, r.Page, r.Contact = mask(r.Title), mask(r.Text), mask(r.Tool), "", ""
	if r, err = clean(r); err != nil {
		return 0, err
	}
	// An agent that loops does not use up what the person may send.
	if !s.allow(actor.Connection, s.Now()) {
		return 0, kernel.Fail(kernel.Exhausted, "at most %d reports an hour; try again later", perHour)
	}
	if requestID == "" {
		requestID = s.NewID().String()
	}
	// Two people may choose the same id; postgate knows only one mailgate.
	sum := sha256.Sum256([]byte(actor.ID.String() + "\n" + requestID))
	t, err := s.Inbox.Submit(ctx, r, Meta{RequestID: hex.EncodeToString(sum[:]), Reporter: actor.ID, AppVersion: s.Version, Agent: true})
	return s.keep(ctx, actor, Operator, r, t, err)
}
