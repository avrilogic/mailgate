package mail

import (
	"strings"
	"testing"
	"time"
	"uuid"

	"mailgate/internal/kernel"
)

func box(t *testing.T, level Level, allow ...string) *Mailbox {
	t.Helper()
	s := settings()
	s.Level, s.Allowlist = level, allow
	m, err := NewMailbox(uuid.NewV7(), uuid.NewV7(), s, nil, Folders{}, now)
	if err != nil {
		t.Fatal(err)
	}
	return m
}

var agent = kernel.Actor{ID: uuid.NewV7(), Connection: uuid.NewV7()}

func draftIn(t *testing.T, m *Mailbox, st DraftState) *Draft {
	t.Helper()
	d, err := NewDraft(uuid.NewV7(), m, agent, Content{To: []string{"anna@friends.test"}, Subject: "Hi", Text: "Hello"}, Reply{}, now)
	if err != nil {
		t.Fatal(err)
	}
	d.d.State = st
	if st == StateSending {
		d.d.SendingSince = now
	}
	return d
}

var allStates = []DraftState{StateDraft, StateWaiting, StateApproved, StateSending, StateSent, StateRejected, StateFailed}

func TestNewDraft(t *testing.T) {
	m := box(t, LevelApprove)
	d, err := NewDraft(uuid.NewV7(), m, agent, Content{To: []string{"Anna <ANNA@friends.test>", "anna@friends.test"}, Subject: " Re:   x ", Text: "t"},
		Reply{MessageID: "1@bank.test", References: []string{"<0@bank.test>"}}, now)
	if err != nil {
		t.Fatal(err)
	}
	x := d.Data()
	if len(x.To) != 1 || x.To[0] != "anna@friends.test" || x.Subject != "Re: x" || x.State != StateDraft || x.Connection != agent.Connection {
		t.Errorf("cleaned: %+v", x)
	}
	if x.InReplyTo != "<1@bank.test>" || strings.Join(x.References, " ") != "<0@bank.test> <1@bank.test>" {
		t.Errorf("threading: %q %v", x.InReplyTo, x.References)
	}
	if !strings.HasSuffix(x.MessageID, "@example.com>") {
		t.Errorf("message id: %s", x.MessageID)
	}
	if _, err := NewDraft(uuid.NewV7(), box(t, LevelRead), agent, Content{}, Reply{}, now); !kernel.Is(err, kernel.Forbidden) {
		t.Errorf("read-only mailbox: %v", err)
	}
	if _, err := NewDraft(uuid.NewV7(), m, agent, Content{To: []string{"nope"}}, Reply{}, now); !kernel.Is(err, kernel.Invalid) {
		t.Errorf("bad recipient: %v", err)
	}
}

// Every action in every state: what is allowed and where it leads.
func TestTransitions(t *testing.T) {
	m := box(t, LevelApprove)
	later := now.Add(time.Minute)
	actions := map[string]struct {
		do      func(d *Draft) error
		allowed map[DraftState]DraftState
	}{
		"edit": {func(d *Draft) error { return d.Edit(m, Content{To: []string{"b@x.test"}, Text: "new"}, later) },
			map[DraftState]DraftState{StateDraft: StateDraft, StateWaiting: StateDraft, StateApproved: StateDraft, StateRejected: StateDraft, StateFailed: StateDraft}},
		"request": {func(d *Draft) error { _, err := d.RequestSend(m, 0, later); return err },
			map[DraftState]DraftState{StateDraft: StateWaiting}},
		"approve": {func(d *Draft) error { return d.Approve(later) },
			map[DraftState]DraftState{StateWaiting: StateApproved}},
		"reject": {func(d *Draft) error { return d.Reject("no", later) },
			map[DraftState]DraftState{StateWaiting: StateRejected}},
		"send by agent": {func(d *Draft) error { return d.StartSending(false, later) },
			map[DraftState]DraftState{StateApproved: StateSending}},
		"send by owner": {func(d *Draft) error { return d.StartSending(true, later) },
			map[DraftState]DraftState{StateApproved: StateSending, StateFailed: StateSending}},
		"sent": {func(d *Draft) error { return d.MarkSent(later) },
			map[DraftState]DraftState{StateSending: StateSent}},
		"failed": {func(d *Draft) error { return d.MarkFailed("x", later) },
			map[DraftState]DraftState{StateSending: StateFailed}},
	}
	for name, a := range actions {
		for _, st := range allStates {
			d := draftIn(t, m, st)
			err := a.do(d)
			want, ok := a.allowed[st]
			switch {
			case ok && err != nil:
				t.Errorf("%s in %s: %v", name, st, err)
			case ok && d.Data().State != want:
				t.Errorf("%s in %s: now %s, want %s", name, st, d.Data().State, want)
			case !ok && !kernel.Is(err, kernel.Precondition):
				t.Errorf("%s in %s must be refused: %v", name, st, err)
			}
		}
	}
}

func TestEditWithdrawsApproval(t *testing.T) {
	m := box(t, LevelApprove)
	d := draftIn(t, m, StateDraft)
	if dec, err := d.RequestSend(m, 0, now); err != nil || dec != NeedsApproval {
		t.Fatal(dec, err)
	}
	if err := d.Edit(m, Content{To: []string{"x@y.test"}, Text: "changed"}, now); err != nil {
		t.Fatal(err)
	}
	if d.Data().State != StateDraft {
		t.Error("an edited waiting draft must need a new request")
	}
	if err := d.Approve(now); !kernel.Is(err, kernel.Precondition) {
		t.Errorf("the old approval request is gone: %v", err)
	}
}

func TestStalled(t *testing.T) {
	d := draftIn(t, box(t, LevelApprove), StateSending)
	if d.Stalled(now.Add(StallAfter)) || !d.Stalled(now.Add(StallAfter+time.Second)) {
		t.Error("stall time")
	}
	if err := d.StartSending(false, now.Add(time.Hour)); !kernel.Is(err, kernel.Precondition) {
		t.Errorf("an agent never resends a stalled draft: %v", err)
	}
	if err := d.CheckDelete(nil, now); !kernel.Is(err, kernel.Precondition) {
		t.Errorf("a draft being sent cannot be deleted: %v", err)
	}
	if err := d.StartSending(true, now.Add(time.Hour)); err != nil || d.Data().Attempts != 1 {
		t.Errorf("the owner may: %v", err)
	}
}

func TestRequestByLevel(t *testing.T) {
	for level, want := range map[Level]DraftState{LevelApprove: StateWaiting, LevelAllowlist: StateApproved} {
		m := box(t, level, "@friends.test")
		d := draftIn(t, m, StateDraft)
		if _, err := d.RequestSend(m, 0, now); err != nil || d.Data().State != want {
			t.Errorf("%s: %s %v", level, d.Data().State, err)
		}
	}
	// Direct: everything goes, until the daily limit.
	d := box(t, LevelDirect)
	s := settings()
	s.Level, s.DailyLimit = LevelDirect, 2
	if err := d.Change(s, nil, now); err != nil {
		t.Fatal(err)
	}
	if dec, _ := draftIn(t, d, StateDraft).RequestSend(d, 1, now); dec != SendNow {
		t.Errorf("direct under the limit: %v", dec)
	}
	x := draftIn(t, d, StateDraft)
	if dec, _ := x.RequestSend(d, 2, now); dec != NeedsApproval || x.Data().State != StateWaiting {
		t.Errorf("direct at the limit must wait: %v %s", dec, x.Data().State)
	}
	m := box(t, LevelDrafts)
	if _, err := draftIn(t, m, StateDraft).RequestSend(m, 0, now); !kernel.Is(err, kernel.Forbidden) {
		t.Errorf("drafts level: %v", err)
	}
	empty, _ := NewDraft(uuid.NewV7(), box(t, LevelApprove), agent, Content{Text: "x"}, Reply{}, now)
	if _, err := empty.RequestSend(box(t, LevelApprove), 0, now); !kernel.Is(err, kernel.Invalid) {
		t.Errorf("no recipient: %v", err)
	}
}

func TestCompose(t *testing.T) {
	m := box(t, LevelApprove)
	d, _ := NewDraft(uuid.NewV7(), m, agent, Content{To: []string{"anna@friends.test"}, Bcc: []string{"secret@x.test"}, Subject: "Grüße", Text: "Hallo Anna,\nbis bald."}, Reply{MessageID: "<1@a.test>"}, now)
	raw, err := d.Compose(m, now, nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	msg := string(raw)
	for _, want := range []string{"From: jean@example.com\r\n", "To: anna@friends.test\r\n", "Subject: =?utf-8?q?Gr=C3=BC=C3=9Fe?=\r\n", "In-Reply-To: <1@a.test>\r\n", "Content-Type: text/plain; charset=utf-8\r\n", "Hallo Anna,\r\nbis bald."} {
		if !strings.Contains(msg, want) {
			t.Errorf("missing %q in\n%s", want, msg)
		}
	}
	if strings.Contains(msg, "secret@x.test") {
		t.Error("Bcc must not appear in the message")
	}
}

func TestAttachments(t *testing.T) {
	m := box(t, LevelApprove)
	d := draftIn(t, m, StateWaiting)
	f, err := NewAttachment(uuid.NewV7(), "C:\\Users\\x\\Rechnung \"Dez\".pdf", "", []byte("%PDF-1.7 data"), limits.File)
	if err != nil || f.Name != "Rechnung Dez.pdf" || f.Type != "application/pdf" {
		t.Fatalf("cleaned: %+v %v", f.AttachmentInfo, err)
	}
	if err := d.Attach(m, f.AttachmentInfo, limits, now); err != nil || d.Data().State != StateDraft {
		t.Errorf("attaching takes a waiting draft back: %v %s", err, d.Data().State)
	}
	if _, err := NewAttachment(uuid.NewV7(), "big.bin", "", make([]byte, limits.File+1), limits.File); !kernel.Is(err, kernel.Invalid) {
		t.Errorf("too large: %v", err)
	}
	big := AttachmentInfo{ID: uuid.NewV7(), Name: "b", Type: "x/y", Size: limits.Draft()}
	if err := d.Attach(m, big, limits, now); !kernel.Is(err, kernel.Invalid) {
		t.Errorf("total over the limit: %v", err)
	}
	raw, err := d.Compose(m, now, map[uuid.UUID][]byte{f.ID: f.Data}, nil)
	if err != nil {
		t.Fatal(err)
	}
	msg := string(raw)
	for _, want := range []string{"multipart/mixed", "Content-Disposition: attachment; filename=\"Rechnung Dez.pdf\"", "JVBERi0xLjcgZGF0YQ=="} {
		if !strings.Contains(msg, want) {
			t.Errorf("missing %q in\n%s", want, msg)
		}
	}
	if _, err := d.Compose(m, now, nil, nil); err == nil {
		t.Error("a missing file must be an error, not a silent gap")
	}
	if err := d.Detach(m, f.ID, now); err != nil || len(d.Data().Attachments) != 0 {
		t.Errorf("detach: %v", err)
	}
	sent := draftIn(t, m, StateSent)
	if err := sent.Attach(m, f.AttachmentInfo, limits, now); !kernel.Is(err, kernel.Precondition) {
		t.Errorf("a sent draft takes no files: %v", err)
	}
}

func TestHTML(t *testing.T) {
	m := box(t, LevelApprove)
	if _, err := NewDraft(uuid.NewV7(), m, agent, Content{HTML: "<p>Hi</p>"}, Reply{}, now); !kernel.Is(err, kernel.Invalid) {
		t.Errorf("HTML without text: %v", err)
	}
	d, err := NewDraft(uuid.NewV7(), m, agent, Content{To: []string{"a@b.test"}, Text: "Hi", HTML: "<p>Hi <b>there</b></p>"}, Reply{}, now)
	if err != nil {
		t.Fatal(err)
	}
	raw, _ := d.Compose(m, now, nil, nil)
	msg := string(raw)
	for _, want := range []string{"multipart/alternative", "Content-Type: text/plain; charset=utf-8", "Content-Type: text/html; charset=utf-8", "<b>there</b>"} {
		if !strings.Contains(msg, want) {
			t.Errorf("missing %q in\n%s", want, msg)
		}
	}
	if strings.Index(msg, "text/plain; charset") > strings.Index(msg, "text/html") {
		t.Error("the plain part comes first, HTML last (RFC 2046: last is preferred)")
	}
}
