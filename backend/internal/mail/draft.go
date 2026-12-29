package mail

import (
	"bytes"
	"encoding/base64"
	"fmt"
	"io"
	"mime"
	"mime/multipart"
	"mime/quotedprintable"
	"net/textproto"
	"slices"
	"strings"
	"time"
	"unicode/utf8"
	"uuid"

	"mailgate/internal/kernel"
)

// DraftState is where a draft is on its way out.
//
//	draft → waiting → approved → sending → sent
//	                ↘ rejected            ↘ failed
//
// Any change of the content takes it back to draft, so what the owner
// approved is exactly what is sent.
type DraftState string

const (
	StateDraft    DraftState = "draft"
	StateWaiting  DraftState = "waiting"
	StateApproved DraftState = "approved"
	StateSending  DraftState = "sending"
	StateSent     DraftState = "sent"
	StateRejected DraftState = "rejected"
	StateFailed   DraftState = "failed"
)

const (
	maxRecipients = 50
	maxSubject    = 500
	maxText       = 200000
	maxNote       = 500
	maxDraftError = 500

	// StallAfter is how long a send may take at most. A draft that is
	// `sending` for longer was cut off; whether it left is unknown, so only
	// the owner may send it again.
	StallAfter = 5 * time.Minute
)

// Content is what is written.
type Content struct {
	To      []string
	Cc      []string
	Bcc     []string
	Subject string
	Text    string
	// HTML is optional; with it the message carries both, and Text is
	// what plain mail programs show.
	HTML string
}

func cleanList(list []string, what string) ([]string, error) {
	out := make([]string, 0, len(list))
	for _, s := range list {
		if strings.TrimSpace(s) == "" {
			continue
		}
		a, err := Address(s)
		if err != nil {
			return nil, kernel.Fail(kernel.Invalid, "%s: %q is not an e-mail address", what, s)
		}
		if !slices.Contains(out, a) {
			out = append(out, a)
		}
	}
	return out, nil
}

func (c Content) clean() (Content, error) {
	var err error
	if c.To, err = cleanList(c.To, "to"); err != nil {
		return c, err
	}
	if c.Cc, err = cleanList(c.Cc, "cc"); err != nil {
		return c, err
	}
	if c.Bcc, err = cleanList(c.Bcc, "bcc"); err != nil {
		return c, err
	}
	if n := len(c.To) + len(c.Cc) + len(c.Bcc); n > maxRecipients {
		return c, kernel.Fail(kernel.Invalid, "a draft may have at most %d recipients", maxRecipients)
	}
	c.Subject = strings.Join(strings.Fields(c.Subject), " ")
	if utf8.RuneCountInString(c.Subject) > maxSubject {
		return c, kernel.Fail(kernel.Invalid, "the subject may have at most %d characters", maxSubject)
	}
	if !utf8.ValidString(c.Text) || utf8.RuneCountInString(c.Text) > maxText {
		return c, kernel.Fail(kernel.Invalid, "the text must be UTF-8 with at most %d characters", maxText)
	}
	c.HTML = strings.TrimSpace(c.HTML)
	if !utf8.ValidString(c.HTML) || len(c.HTML) > 2*maxText {
		return c, kernel.Fail(kernel.Invalid, "the HTML must be UTF-8 with at most %d bytes", 2*maxText)
	}
	if c.HTML != "" && strings.TrimSpace(c.Text) == "" {
		return c, kernel.Fail(kernel.Invalid, "with HTML, give the plain text version in text too; mail programs without HTML show it")
	}
	return c, nil
}

// Recipients are all addresses the draft goes to.
func (c Content) Recipients() []string {
	return slices.Concat(c.To, c.Cc, c.Bcc)
}

// Copy is where a draft lies in the Drafts folder.
type Copy struct {
	UID      uint32
	Validity uint32
}

// DraftData is a draft as it is stored.
type DraftData struct {
	ID        uuid.UUID
	MailboxID uuid.UUID
	AccountID uuid.UUID
	Version   int64
	State     DraftState
	Content
	InReplyTo  string
	References []string
	// MessageID stays the same for the life of the draft, so a message
	// sent twice is recognisable as one.
	MessageID string
	// Connection is the agent that wrote it; zero if the owner did.
	Connection   uuid.UUID
	DecidedAt    time.Time
	DecisionNote string
	Attachments  []AttachmentInfo
	Copy         Copy
	CopyError    string
	Attempts     int
	LastError    string
	SendingSince time.Time
	SentAt       time.Time
	CreatedAt    time.Time
	UpdatedAt    time.Time
}

// Draft is the aggregate.
type Draft struct{ d DraftData }

// RestoreDraft rebuilds a stored draft; only stores call it.
func RestoreDraft(d DraftData) *Draft { return &Draft{d: d} }

// Data returns a copy.
func (x *Draft) Data() DraftData {
	d := x.d
	d.To, d.Cc, d.Bcc = slices.Clone(d.To), slices.Clone(d.Cc), slices.Clone(d.Bcc)
	d.References = slices.Clone(d.References)
	d.Attachments = slices.Clone(d.Attachments)
	return d
}

// Reply ties a draft to the message it answers.
type Reply struct {
	MessageID  string
	References []string
}

func messageID(id uuid.UUID, address string) string {
	_, domain, _ := strings.Cut(address, "@")
	return "<" + id.String() + "@" + domain + ">"
}

// NewDraft writes a draft in a mailbox that allows drafts.
func NewDraft(id uuid.UUID, m *Mailbox, actor kernel.Actor, c Content, reply Reply, now time.Time) (*Draft, error) {
	if err := m.MayDraft(); err != nil {
		return nil, err
	}
	c, err := c.clean()
	if err != nil {
		return nil, err
	}
	d := DraftData{
		ID: id, MailboxID: m.d.ID, AccountID: m.d.AccountID, Version: 1, State: StateDraft, Content: c,
		MessageID: messageID(id, m.d.Address), Connection: actor.Connection, CreatedAt: now, UpdatedAt: now,
	}
	if reply.MessageID != "" {
		d.InReplyTo = "<" + strings.Trim(reply.MessageID, "<>") + ">"
		for _, r := range reply.References {
			d.References = append(d.References, "<"+strings.Trim(r, "<>")+">")
		}
		d.References = append(d.References, d.InReplyTo)
	}
	return &Draft{d}, nil
}

// Edit replaces the content. A waiting, rejected or failed draft becomes a
// draft again: the owner has to approve the new content.
func (x *Draft) Edit(m *Mailbox, c Content, now time.Time) error {
	if err := m.MayDraft(); err != nil {
		return err
	}
	switch x.d.State {
	case StateDraft, StateWaiting, StateRejected, StateFailed, StateApproved:
	default:
		return kernel.Fail(kernel.Precondition, "the draft is %s and can no longer be changed", x.d.State)
	}
	c, err := c.clean()
	if err != nil {
		return err
	}
	x.d.Content, x.d.State, x.d.UpdatedAt = c, StateDraft, now
	x.d.DecidedAt, x.d.DecisionNote = time.Time{}, ""
	return nil
}

// RequestSend asks for the draft to be sent. The mailbox decides whether
// the owner must approve it first.
func (x *Draft) RequestSend(m *Mailbox, sentToday int, now time.Time) (Decision, error) {
	if x.d.State != StateDraft {
		return 0, kernel.Fail(kernel.Precondition, "only a draft can be sent; this one is %s", x.d.State)
	}
	if len(x.d.Recipients()) == 0 {
		return 0, kernel.Fail(kernel.Invalid, "the draft has no recipient")
	}
	if strings.TrimSpace(x.d.Subject) == "" && strings.TrimSpace(x.d.Text) == "" {
		return 0, kernel.Fail(kernel.Invalid, "the draft has neither subject nor text")
	}
	decision, err := m.SendDecision(x.d.Recipients(), sentToday)
	if err != nil {
		return 0, err
	}
	x.d.UpdatedAt = now
	if decision == SendNow {
		x.d.State, x.d.DecidedAt, x.d.DecisionNote = StateApproved, now, string(m.d.Level)
	} else {
		x.d.State = StateWaiting
	}
	return decision, nil
}

// Approve lets a waiting draft go. Only the owner calls it, with the version
// they saw.
func (x *Draft) Approve(now time.Time) error {
	if x.d.State != StateWaiting {
		return kernel.Fail(kernel.Precondition, "only a waiting draft can be approved; this one is %s", x.d.State)
	}
	x.d.State, x.d.DecidedAt, x.d.DecisionNote, x.d.UpdatedAt = StateApproved, now, "", now
	return nil
}

// Reject stops a waiting draft; the note tells the agent why.
func (x *Draft) Reject(note string, now time.Time) error {
	if x.d.State != StateWaiting {
		return kernel.Fail(kernel.Precondition, "only a waiting draft can be rejected; this one is %s", x.d.State)
	}
	note = strings.TrimSpace(note)
	if utf8.RuneCountInString(note) > maxNote {
		return kernel.Fail(kernel.Invalid, "the note may have at most %d characters", maxNote)
	}
	x.d.State, x.d.DecidedAt, x.d.DecisionNote, x.d.UpdatedAt = StateRejected, now, note, now
	return nil
}

// StartSending claims the draft for one send; the claim is saved before the
// network is touched. A failed or stalled send is started again only by the
// owner (byOwner).
func (x *Draft) StartSending(byOwner bool, now time.Time) error {
	switch {
	case x.d.State == StateApproved:
	case byOwner && (x.d.State == StateFailed || x.Stalled(now)):
	default:
		return kernel.Fail(kernel.Precondition, "the draft is %s and cannot be sent now", x.d.State)
	}
	x.d.State, x.d.SendingSince, x.d.UpdatedAt, x.d.LastError = StateSending, now, now, ""
	x.d.Attempts++
	return nil
}

// MarkSent ends a send the server accepted.
func (x *Draft) MarkSent(now time.Time) error {
	if x.d.State != StateSending {
		return kernel.Fail(kernel.Precondition, "the draft is not being sent; it is %s", x.d.State)
	}
	x.d.State, x.d.SentAt, x.d.UpdatedAt = StateSent, now, now
	return nil
}

// MarkFailed ends a send that did not go through.
func (x *Draft) MarkFailed(reason string, now time.Time) error {
	if x.d.State != StateSending {
		return kernel.Fail(kernel.Precondition, "the draft is not being sent; it is %s", x.d.State)
	}
	if r := []rune(reason); len(r) > maxDraftError {
		reason = string(r[:maxDraftError])
	}
	x.d.State, x.d.LastError, x.d.UpdatedAt = StateFailed, reason, now
	return nil
}

// Copied notes where the copy in the Drafts folder is, or why there is none.
func (x *Draft) Copied(c Copy, failure error) {
	x.d.Copy, x.d.CopyError = c, ""
	if failure != nil {
		x.d.CopyError = failure.Error()
	}
}

// CheckDelete refuses to delete a draft that is on its way, or whose
// recipients still have a link to one of its files (shared): it would go
// with the draft.
func (x *Draft) CheckDelete(shared []*SharedFile, now time.Time) error {
	if x.d.State == StateSent {
		for _, f := range shared {
			if f.Available(now) {
				return kernel.Fail(kernel.Precondition, "the mail has a link to %q, which works until %s; the owner can stop sharing the file in the Outbox, then this can be deleted",
					f.d.Name, f.d.LastDay().Format("2 January 2006"))
			}
		}
	}
	if x.d.State == StateSending && !x.Stalled(now) {
		return kernel.Fail(kernel.Precondition, "the draft is being sent; wait for the result")
	}
	return nil
}

// Stalled reports a send that never finished.
func (x *Draft) Stalled(now time.Time) bool {
	return x.d.State == StateSending && now.Sub(x.d.SendingSince) > StallAfter
}

// Compose builds the message as it is sent and filed: plain text in UTF-8,
// with the files as multipart/mixed. files are the bytes of the draft's
// attachments; a missing one is an error, not a silent gap. links are the
// files the mail does not carry. Bcc is not written; the server gets those
// addresses as recipients only.
func (x *Draft) Compose(m *Mailbox, date time.Time, files map[uuid.UUID][]byte, links []Link) ([]byte, error) {
	d := x.d
	d.Text, d.HTML = withLinks(d.Content, links)
	d.Attachments = slices.DeleteFunc(slices.Clone(d.Attachments), func(a AttachmentInfo) bool { return a.Link })
	if len(links) != len(x.d.Attachments)-len(d.Attachments) {
		return nil, fmt.Errorf("draft %s has %d files behind links, %d given", d.ID, len(x.d.Attachments)-len(d.Attachments), len(links))
	}
	var b bytes.Buffer
	header := func(k, v string) {
		if v != "" {
			fmt.Fprintf(&b, "%s: %s\r\n", k, v)
		}
	}
	header("From", m.d.Address)
	header("To", strings.Join(d.To, ", "))
	header("Cc", strings.Join(d.Cc, ", "))
	header("Subject", mime.QEncoding.Encode("utf-8", d.Subject))
	header("Date", date.Format(time.RFC1123Z))
	header("Message-ID", d.MessageID)
	header("In-Reply-To", d.InReplyTo)
	header("References", strings.Join(d.References, " "))
	header("MIME-Version", "1.0")
	header("User-Agent", "mailgate")
	qp := func(w io.Writer, t string) {
		q := quotedprintable.NewWriter(w)
		_, _ = q.Write([]byte(strings.ReplaceAll(strings.ReplaceAll(t, "\r\n", "\n"), "\n", "\r\n")))
		_ = q.Close()
	}
	// body is the text, or text and HTML as alternatives, with the
	// Content-Type that names it.
	var body bytes.Buffer
	bodyType := "text/plain; charset=utf-8"
	bodyQP := true
	if d.HTML == "" {
		qp(&body, d.Text)
	} else {
		alt := multipart.NewWriter(&body)
		bodyType, bodyQP = `multipart/alternative; boundary="`+alt.Boundary()+`"`, false
		for _, p := range []struct{ typ, content string }{{"text/plain", d.Text}, {"text/html", d.HTML}} {
			w, _ := alt.CreatePart(textproto.MIMEHeader{
				"Content-Type": {p.typ + "; charset=utf-8"}, "Content-Transfer-Encoding": {"quoted-printable"},
			})
			qp(w, p.content)
		}
		_ = alt.Close()
	}
	if len(d.Attachments) == 0 {
		header("Content-Type", bodyType)
		if bodyQP {
			header("Content-Transfer-Encoding", "quoted-printable")
		}
		b.WriteString("\r\n")
		b.Write(body.Bytes())
		return b.Bytes(), nil
	}
	mw := multipart.NewWriter(&b)
	header("Content-Type", `multipart/mixed; boundary="`+mw.Boundary()+`"`)
	b.WriteString("\r\n")
	h := textproto.MIMEHeader{"Content-Type": {bodyType}}
	if bodyQP {
		h.Set("Content-Transfer-Encoding", "quoted-printable")
	}
	tp, _ := mw.CreatePart(h)
	_, _ = tp.Write(body.Bytes())
	for _, a := range d.Attachments {
		data, ok := files[a.ID]
		if !ok {
			return nil, fmt.Errorf("attachment %s of draft %s has no data", a.ID, d.ID)
		}
		// The type may bring parameters of its own ("text/plain; charset=utf-8").
		typ, params, err := mime.ParseMediaType(a.Type)
		if err != nil {
			typ, params = "application/octet-stream", map[string]string{}
		}
		params["name"] = mime.QEncoding.Encode("utf-8", a.Name)
		ap, _ := mw.CreatePart(textproto.MIMEHeader{
			"Content-Type":              {mime.FormatMediaType(typ, params)},
			"Content-Disposition":       {mime.FormatMediaType("attachment", map[string]string{"filename": a.Name})},
			"Content-Transfer-Encoding": {"base64"},
		})
		enc := base64.StdEncoding.EncodeToString(data)
		for len(enc) > 76 {
			_, _ = io.WriteString(ap, enc[:76]+"\r\n")
			enc = enc[76:]
		}
		_, _ = io.WriteString(ap, enc+"\r\n")
	}
	_ = mw.Close()
	return b.Bytes(), nil
}
