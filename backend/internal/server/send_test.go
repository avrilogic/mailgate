package server_test

import (
	"fmt"
	"strings"
	"testing"

	"github.com/emersion/go-imap/v2"
	"github.com/modelcontextprotocol/go-sdk/mcp"
)

func count(t *testing.T, w *world, folder string) uint32 {
	t.Helper()
	st, err := w.mail.Mailbox.Status(folder, &imap.StatusOptions{NumMessages: true})
	if err != nil {
		t.Fatal(err)
	}
	return *st.NumMessages
}

func (p *person) levelLimit(id, level string, limit int) {
	p.w.t.Helper()
	var got struct {
		Mailbox struct {
			Version  string
			Settings map[string]any
		}
	}
	p.must("MailboxService/GetMailbox", map[string]any{"id": id}, &got)
	s := got.Mailbox.Settings
	s["sendLevel"] = level
	s["dailyLimit"] = limit
	p.must("MailboxService/UpdateMailbox", map[string]any{"id": id, "version": got.Mailbox.Version, "settings": s}, nil)
}

func (p *person) level(id, level string, allow ...string) {
	p.w.t.Helper()
	var got struct {
		Mailbox struct {
			Version  string
			Settings map[string]any
		}
	}
	p.must("MailboxService/GetMailbox", map[string]any{"id": id}, &got)
	s := got.Mailbox.Settings
	s["sendLevel"] = level
	s["allowlist"] = allow
	p.must("MailboxService/UpdateMailbox", map[string]any{"id": id, "version": got.Mailbox.Version, "settings": s}, nil)
}

type draft struct {
	ID, State, DecisionNote, LastError string
	Version                            float64
}

func draftOf(t *testing.T, s *mcp.ClientSession, name string, args map[string]any) (draft, string) {
	t.Helper()
	out, msg := tool(t, s, name, args)
	if msg != "" {
		return draft{}, msg
	}
	return draft{
		ID: fmt.Sprint(out["id"]), State: fmt.Sprint(out["state"]), Version: out["version"].(float64),
		DecisionNote: fmt.Sprint(out["decision_note"]), LastError: fmt.Sprint(out["last_error"]),
	}, ""
}

type webDraft struct {
	ID, Version, State, DecisionNote, LastError string
}

func (p *person) draft(id string) webDraft {
	var out struct{ Draft webDraft }
	p.must("DraftService/GetDraft", map[string]any{"id": id}, &out)
	return out.Draft
}

func TestDraftAndSendWithApproval(t *testing.T) {
	w := start(t)
	jean := w.person("jean@example.test")
	work := jean.mailbox("Work")
	uid := w.mail.Add(t, "INBOX", bankMail)
	s, _ := jean.agent(work)

	// A reply lands in Drafts, threaded and addressed (2.1).
	d, msg := draftOf(t, s, "create_draft", map[string]any{"mailbox_id": work, "text": "Thanks!", "reply_to": map[string]any{"uid": uid}})
	if msg != "" || d.State != "draft" {
		t.Fatalf("create_draft: %+v %s", d, msg)
	}
	if count(t, w, "Drafts") != 1 {
		t.Errorf("the draft must be in Drafts")
	}
	out, _ := tool(t, s, "get_draft", map[string]any{"draft_id": d.ID})
	if out["subject"] != "Re: Your statement" || out["in_reply_to"] != "<1@bank.test>" || fmt.Sprint(out["to"]) != "[info@bank.test]" {
		t.Errorf("reply defaults: %v", out)
	}
	// An update replaces the copy (2.2).
	d, msg = draftOf(t, s, "update_draft", map[string]any{"draft_id": d.ID, "version": d.Version, "to": []string{"info@bank.test"}, "subject": "Re: Your statement", "text": "Thanks a lot!"})
	if msg != "" || count(t, w, "Drafts") != 1 {
		t.Fatalf("update_draft: %s, drafts %d", msg, count(t, w, "Drafts"))
	}

	// Sending waits; nothing leaves (3.1).
	d, msg = draftOf(t, s, "send_draft", map[string]any{"draft_id": d.ID, "version": d.Version})
	if msg != "" || d.State != "waiting" || len(w.mail.Sent()) != 0 {
		t.Fatalf("send_draft: %+v %s, sent %d", d, msg, len(w.mail.Sent()))
	}
	// A change withdraws the request (3.4).
	d, _ = draftOf(t, s, "update_draft", map[string]any{"draft_id": d.ID, "version": d.Version, "to": []string{"info@bank.test"}, "subject": "Re: Your statement", "text": "Thank you!"})
	if d.State != "draft" {
		t.Errorf("edited waiting draft: %s", d.State)
	}
	d, _ = draftOf(t, s, "send_draft", map[string]any{"draft_id": d.ID, "version": d.Version})

	// The agent cannot approve; the owner can, with the version shown (3.2).
	seen := jean.draft(d.ID)
	if err := jean.call("DraftService/ApproveDraft", map[string]any{"id": d.ID, "version": "1"}, nil); err == nil || !strings.Contains(err.Error(), "aborted") {
		t.Errorf("approving an old version: %v", err)
	}
	var approved struct{ Draft webDraft }
	jean.must("DraftService/ApproveDraft", map[string]any{"id": d.ID, "version": seen.Version}, &approved)
	if approved.Draft.State != "DRAFT_STATE_SENT" {
		t.Fatalf("approved: %+v", approved.Draft)
	}
	sent := w.mail.Sent()
	if len(sent) != 1 || sent[0].To[0] != "info@bank.test" || !strings.Contains(string(sent[0].Data), "Thank you!") {
		t.Fatalf("sent: %+v", sent)
	}
	if count(t, w, "Sent") != 1 || count(t, w, "Drafts") != 0 {
		t.Errorf("after sending: sent %d, drafts %d", count(t, w, "Sent"), count(t, w, "Drafts"))
	}
	if err := jean.call("DraftService/ApproveDraft", map[string]any{"id": d.ID, "version": approved.Draft.Version}, nil); err == nil {
		t.Error("a sent draft is not sent twice")
	}

	// Rejected with a note the agent can read (3.3).
	r, _ := draftOf(t, s, "create_draft", map[string]any{"mailbox_id": work, "to": []string{"boss@work.test"}, "subject": "Quit", "text": "I quit."})
	r, _ = draftOf(t, s, "send_draft", map[string]any{"draft_id": r.ID, "version": r.Version})
	jean.must("DraftService/RejectDraft", map[string]any{"id": r.ID, "version": jean.draft(r.ID).Version, "note": "Not today."}, nil)
	r, _ = draftOf(t, s, "get_draft", map[string]any{"draft_id": r.ID})
	if r.State != "rejected" || r.DecisionNote != "Not today." || len(w.mail.Sent()) != 1 {
		t.Errorf("rejected: %+v", r)
	}
}

func TestSendLevels(t *testing.T) {
	w := start(t)
	jean := w.person("jean@example.test")
	box := jean.mailbox("Work")
	s, _ := jean.agent(box)

	// Read only: no drafts (2.3).
	jean.level(box, "SEND_LEVEL_READ")
	if _, msg := draftOf(t, s, "create_draft", map[string]any{"mailbox_id": box, "to": []string{"a@friends.test"}, "text": "x"}); !strings.Contains(msg, "reading only") {
		t.Errorf("read level: %q", msg)
	}

	// Allowlist: listed recipients go out at once, others wait (3.5).
	jean.level(box, "SEND_LEVEL_ALLOWLIST", "@friends.test", "refuse@example.test")
	a, _ := draftOf(t, s, "create_draft", map[string]any{"mailbox_id": box, "to": []string{"anna@friends.test"}, "subject": "Hi", "text": "x"})
	a, msg := draftOf(t, s, "send_draft", map[string]any{"draft_id": a.ID, "version": a.Version})
	if msg != "" || a.State != "sent" || len(w.mail.Sent()) != 1 {
		t.Errorf("allowed recipient: %+v %s", a, msg)
	}
	b, _ := draftOf(t, s, "create_draft", map[string]any{"mailbox_id": box, "to": []string{"anna@friends.test"}, "cc": []string{"boss@work.test"}, "subject": "Hi", "text": "x"})
	b, _ = draftOf(t, s, "send_draft", map[string]any{"draft_id": b.ID, "version": b.Version})
	if b.State != "waiting" || len(w.mail.Sent()) != 1 {
		t.Errorf("one recipient not allowed: %+v", b)
	}

	// The server refuses: failed with its reason; only the owner retries (3.6).
	c, _ := draftOf(t, s, "create_draft", map[string]any{"mailbox_id": box, "to": []string{"refuse@example.test"}, "subject": "Hi", "text": "x"})
	c, _ = draftOf(t, s, "send_draft", map[string]any{"draft_id": c.ID, "version": c.Version})
	if c.State != "failed" || !strings.Contains(c.LastError, "No such user") {
		t.Errorf("refused by the server: %+v", c)
	}
	if _, msg := draftOf(t, s, "send_draft", map[string]any{"draft_id": c.ID, "version": c.Version}); !strings.Contains(msg, "only a draft") {
		t.Errorf("an agent cannot resend a failed draft: %q", msg)
	}
	var retried struct{ Draft webDraft }
	jean.must("DraftService/RetryDraft", map[string]any{"id": c.ID, "version": jean.draft(c.ID).Version}, &retried)
	if retried.Draft.State != "DRAFT_STATE_FAILED" {
		t.Errorf("retry by the owner: %+v", retried.Draft)
	}
	// Direct with a daily limit of 2: the third waits (the allowlist send
	// above counts too).
	jean.levelLimit(box, "SEND_LEVEL_DIRECT", 2)
	e, _ := draftOf(t, s, "create_draft", map[string]any{"mailbox_id": box, "to": []string{"x@any.test"}, "subject": "Hi", "text": "x"})
	e, _ = draftOf(t, s, "send_draft", map[string]any{"draft_id": e.ID, "version": e.Version})
	if e.State != "sent" {
		t.Errorf("direct: %+v", e)
	}
	f, _ := draftOf(t, s, "create_draft", map[string]any{"mailbox_id": box, "to": []string{"y@any.test"}, "subject": "Hi", "text": "x"})
	f, _ = draftOf(t, s, "send_draft", map[string]any{"draft_id": f.ID, "version": f.Version})
	if f.State != "waiting" {
		t.Errorf("direct over the daily limit must wait: %+v", f)
	}
	// Drafts level: drafts yes, sending no.
	jean.level(box, "SEND_LEVEL_DRAFTS")
	d, _ := draftOf(t, s, "create_draft", map[string]any{"mailbox_id": box, "to": []string{"anna@friends.test"}, "text": "x"})
	if _, msg := draftOf(t, s, "send_draft", map[string]any{"draft_id": d.ID, "version": d.Version}); !strings.Contains(msg, "allows drafts only") {
		t.Errorf("drafts level: %q", msg)
	}
}
