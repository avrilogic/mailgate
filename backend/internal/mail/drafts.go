package mail

import (
	"context"
	"log/slog"
	"strconv"
	"strings"
	"time"
	"uuid"

	"mailgate/internal/kernel"
)

// ReplyTo names the message a draft answers.
type ReplyTo struct {
	Folder string
	UID    uint32
}

// CreateDraft writes a draft and files a copy in the Drafts folder. A reply
// takes its threading headers from the message, and its subject and
// recipient when none are given.
func (s *Service) CreateDraft(ctx context.Context, actor kernel.Actor, mailbox uuid.UUID, c Content, reply *ReplyTo) (d *Draft, err error) {
	defer func() { s.draftChanged(actor, d); s.Audit.Record(ctx, actor, "create_draft", mailbox, object(d), err) }()
	m, l, err := s.open(ctx, actor, mailbox)
	if err != nil {
		return nil, err
	}
	if err := m.MayDraft(); err != nil {
		return nil, err
	}
	var r Reply
	if reply != nil {
		orig, err := s.IMAP.Message(ctx, l, reply.Folder, reply.UID, 1)
		if err != nil {
			return nil, err
		}
		r = Reply{MessageID: orig.MessageID, References: orig.References}
		if strings.TrimSpace(c.Subject) == "" {
			c.Subject = orig.Subject
			if !strings.HasPrefix(strings.ToLower(c.Subject), "re:") {
				c.Subject = "Re: " + c.Subject
			}
		}
		if len(c.To) == 0 {
			c.To = orig.ReplyTo
			if len(c.To) == 0 {
				c.To = orig.From
			}
		}
	}
	d, err = NewDraft(s.NewID(), m, actor, c, r, s.Now())
	if err != nil {
		return nil, err
	}
	if err := s.Drafts.InsertDraft(ctx, d); err != nil {
		return nil, err
	}
	return s.copyToDrafts(ctx, actor, m, l, d, Copy{})
}

// copyToDrafts files the draft's current content in the Drafts folder and
// removes the previous copy. A failure is noted on the draft, not returned:
// the draft itself is safe in mailgate.
func (s *Service) copyToDrafts(ctx context.Context, actor kernel.Actor, m *Mailbox, l Login, d *Draft, old Copy) (*Draft, error) {
	ctx = context.WithoutCancel(ctx)
	msg, err := s.compose(ctx, actor, m, d)
	var c Copy
	if err == nil {
		c, err = s.IMAP.Append(ctx, l, m.d.DraftsFolder, msg, true)
	}
	d.Copied(c, err)
	if old.UID != 0 {
		if err := s.IMAP.Remove(ctx, l, m.d.DraftsFolder, old); err != nil {
			slog.Warn("old draft copy not removed", "draft", d.d.ID, "err", err)
		}
	}
	return s.Drafts.SaveDraft(ctx, actor, d)
}

// compose builds the message with the bytes of its attachments. Files behind
// links are there from now on for as long as the message says.
func (s *Service) compose(ctx context.Context, actor kernel.Actor, m *Mailbox, d *Draft) ([]byte, error) {
	links, err := s.renewLinks(ctx, actor, d)
	if err != nil {
		return nil, err
	}
	files := map[uuid.UUID][]byte{}
	if len(d.d.Attachments) > 0 {
		if files, err = s.Drafts.DraftFiles(ctx, actor, d.d.ID); err != nil {
			return nil, err
		}
	}
	return d.Compose(m, s.Now(), files, links)
}

func object(d *Draft) string {
	if d == nil {
		return ""
	}
	return d.d.ID.String()
}

// loadDraft returns a draft the actor may touch, at the version read.
func (s *Service) loadDraft(ctx context.Context, actor kernel.Actor, id uuid.UUID, version int64) (*Draft, error) {
	d, err := s.Drafts.GetDraft(ctx, actor, id)
	if err != nil {
		return nil, err
	}
	if !actor.MayUse(d.d.MailboxID) {
		return nil, kernel.Fail(kernel.NotFound, "there is no such draft")
	}
	if version != 0 && d.d.Version != version {
		return nil, kernel.Fail(kernel.Conflict, "the draft was changed in the meantime; read it again with get_draft")
	}
	return d, nil
}

// GetDraft returns one draft.
func (s *Service) GetDraft(ctx context.Context, actor kernel.Actor, id uuid.UUID) (*Draft, error) {
	return s.loadDraft(ctx, actor, id, 0)
}

// Stalled tells the edge whether a send never finished.
func (s *Service) Stalled(d *Draft) bool { return d.Stalled(s.Now()) }

// ListDrafts returns drafts the actor may see, newest first, and where the
// next page starts.
func (s *Service) ListDrafts(ctx context.Context, actor kernel.Actor, f DraftFilter) ([]*Draft, uuid.UUID, error) {
	if f.Limit < 0 || f.Limit > maxLimit {
		return nil, uuid.Nil(), kernel.Fail(kernel.Invalid, "page size must be 1 to %d", maxLimit)
	}
	if f.Limit == 0 {
		f.Limit = defaultLimit
	}
	if f.Mailbox != uuid.Nil() && !actor.MayUse(f.Mailbox) {
		return nil, uuid.Nil(), kernel.Fail(kernel.NotFound, "there is no such mailbox")
	}
	size := f.Limit
	f.Limit++
	rows, err := s.Drafts.ListDrafts(ctx, actor, f)
	if err != nil {
		return nil, uuid.Nil(), err
	}
	var next uuid.UUID
	if len(rows) > size {
		rows, next = rows[:size], rows[size-1].d.ID
	}
	list := rows[:0]
	for _, d := range rows {
		if actor.MayUse(d.d.MailboxID) {
			list = append(list, d)
		}
	}
	return list, next, nil
}

// UpdateDraft replaces the content of a draft and its copy.
func (s *Service) UpdateDraft(ctx context.Context, actor kernel.Actor, id uuid.UUID, version int64, c Content) (d *Draft, err error) {
	defer func() {
		s.draftChanged(actor, d)
		s.Audit.Record(ctx, actor, "update_draft", mailboxOf(d), id.String(), err)
	}()
	if d, err = s.loadDraft(ctx, actor, id, version); err != nil {
		return d, err
	}
	m, l, err := s.open(ctx, actor, d.d.MailboxID)
	if err != nil {
		return d, err
	}
	old := d.d.Copy
	if err := d.Edit(m, c, s.Now()); err != nil {
		return d, err
	}
	if d, err = s.Drafts.SaveDraft(ctx, actor, d); err != nil {
		return d, err
	}
	return s.copyToDrafts(ctx, actor, m, l, d, old)
}

func mailboxOf(d *Draft) uuid.UUID {
	if d == nil {
		return uuid.Nil()
	}
	return d.d.MailboxID
}

// DeleteDraft removes a draft and its copy.
func (s *Service) DeleteDraft(ctx context.Context, actor kernel.Actor, id uuid.UUID, version int64) (err error) {
	var d *Draft
	defer func() {
		s.draftChanged(actor, d)
		s.Audit.Record(ctx, actor, "delete_draft", mailboxOf(d), id.String(), err)
	}()
	if d, err = s.loadDraft(ctx, actor, id, version); err != nil {
		return err
	}
	shared, err := s.sharedOf(ctx, actor, d)
	if err != nil {
		return err
	}
	if err := d.CheckDelete(shared, s.Now()); err != nil {
		return err
	}
	m, l, err := s.open(ctx, actor, d.d.MailboxID)
	if err != nil {
		return err
	}
	if err := s.Drafts.DeleteDraft(ctx, actor, d); err != nil {
		return err
	}
	if d.d.Copy.UID != 0 && d.d.State != StateSent {
		if err := s.IMAP.Remove(context.WithoutCancel(ctx), l, m.d.DraftsFolder, d.d.Copy); err != nil {
			slog.Warn("draft copy not removed", "draft", id, "err", err)
		}
	}
	return nil
}

// SendDraft asks for a draft to be sent. Depending on the mailbox it waits
// for the owner or goes out at once.
func (s *Service) SendDraft(ctx context.Context, actor kernel.Actor, id uuid.UUID, version int64) (d *Draft, err error) {
	defer func() {
		s.draftChanged(actor, d)
		s.Audit.Record(ctx, actor, "send_draft", mailboxOf(d), id.String(), err)
	}()
	if d, err = s.loadDraft(ctx, actor, id, version); err != nil {
		return d, err
	}
	m, l, err := s.open(ctx, actor, d.d.MailboxID)
	if err != nil {
		return d, err
	}
	sentToday, err := s.Drafts.SentWithoutApproval(ctx, actor, m.d.ID, s.Now().Add(-24*time.Hour))
	if err != nil {
		return d, err
	}
	decision, err := d.RequestSend(m, sentToday, s.Now())
	if err != nil {
		return d, err
	}
	// A file behind a link may be gone by now. Better said here than to the
	// owner, or after the attempt.
	if _, err := s.renewLinks(ctx, actor, d); err != nil {
		return d, err
	}
	if decision == NeedsApproval {
		// Nobody should approve what the mail server then refuses. Without
		// approval it is asked while sending.
		if err := s.fitsServer(ctx, actor, m, l, d); err != nil {
			return d, err
		}
	}
	if d, err = s.Drafts.SaveDraft(ctx, actor, d); err != nil {
		return d, err
	}
	if decision == NeedsApproval {
		if s.Notifier != nil {
			s.Notifier.Waiting(context.WithoutCancel(ctx), actor.ID, d.Data(), m.d.Name)
		}
		return d, nil
	}
	return s.deliver(ctx, actor, m, l, d, false)
}

// fitsServer refuses a draft with files that is larger than the mail server
// takes.
func (s *Service) fitsServer(ctx context.Context, actor kernel.Actor, m *Mailbox, l Login, d *Draft) error {
	if len(d.d.Attachments) == 0 {
		return nil
	}
	most, err := s.SMTP.MaxMessage(ctx, l)
	if err != nil {
		// Asking the owner need not wait for the mail server; it is asked
		// again when the draft is sent.
		slog.Warn("size limit of the mail server not known", "draft", d.d.ID, "err", err)
		return nil
	}
	if most == 0 {
		return nil
	}
	msg, err := s.compose(ctx, actor, m, d)
	if err != nil {
		return err
	}
	return FitsServer(len(msg), most)
}

// Approve lets a waiting draft go and sends it. Only the owner may.
func (s *Service) Approve(ctx context.Context, actor kernel.Actor, id uuid.UUID, version int64) (d *Draft, err error) {
	defer func() {
		s.draftChanged(actor, d)
		s.Audit.Record(ctx, actor, "approve", mailboxOf(d), id.String(), err)
	}()
	if actor.Agent() {
		return nil, kernel.Fail(kernel.Forbidden, "only the owner can approve a draft")
	}
	if d, err = s.loadDraft(ctx, actor, id, version); err != nil {
		return d, err
	}
	m, l, err := s.open(ctx, actor, d.d.MailboxID)
	if err != nil {
		return d, err
	}
	if err := d.Approve(s.Now()); err != nil {
		return d, err
	}
	if d, err = s.Drafts.SaveDraft(ctx, actor, d); err != nil {
		return d, err
	}
	return s.deliver(ctx, actor, m, l, d, true)
}

// Reject stops a waiting draft. Only the owner may.
func (s *Service) Reject(ctx context.Context, actor kernel.Actor, id uuid.UUID, version int64, note string) (d *Draft, err error) {
	defer func() { s.draftChanged(actor, d); s.Audit.Record(ctx, actor, "reject", mailboxOf(d), id.String(), err) }()
	if actor.Agent() {
		return nil, kernel.Fail(kernel.Forbidden, "only the owner can reject a draft")
	}
	if d, err = s.loadDraft(ctx, actor, id, version); err != nil {
		return d, err
	}
	if err := d.Reject(note, s.Now()); err != nil {
		return d, err
	}
	return s.Drafts.SaveDraft(ctx, actor, d)
}

// Retry sends a failed or stalled draft again. Only the owner may: whether
// the earlier try arrived is unknown.
func (s *Service) Retry(ctx context.Context, actor kernel.Actor, id uuid.UUID, version int64) (d *Draft, err error) {
	defer func() { s.draftChanged(actor, d); s.Audit.Record(ctx, actor, "retry", mailboxOf(d), id.String(), err) }()
	if actor.Agent() {
		return nil, kernel.Fail(kernel.Forbidden, "only the owner can send a draft again")
	}
	if d, err = s.loadDraft(ctx, actor, id, version); err != nil {
		return d, err
	}
	m, l, err := s.open(ctx, actor, d.d.MailboxID)
	if err != nil {
		return d, err
	}
	return s.deliver(ctx, actor, m, l, d, true)
}

// deliver sends in three steps: claim, send, note the result. No
// transaction is open while the network is used; the saved claim keeps a
// second caller away. Then the copy goes to StateSent and leaves Drafts.
func (s *Service) deliver(ctx context.Context, actor kernel.Actor, m *Mailbox, l Login, d *Draft, byOwner bool) (*Draft, error) {
	if err := d.StartSending(byOwner, s.Now()); err != nil {
		return d, err
	}
	d, err := s.Drafts.SaveDraft(ctx, actor, d)
	if err != nil {
		return d, err
	}
	ctx = context.WithoutCancel(ctx)
	msg, sendErr := s.compose(ctx, actor, m, d)
	if sendErr == nil {
		sendErr = s.SMTP.Send(ctx, l, m.d.Address, d.d.Recipients(), msg)
	}
	if sendErr != nil {
		reason := "the connection broke while sending; the message may or may not have left"
		if kernel.Is(sendErr, kernel.Precondition) {
			reason = sendErr.Error()
		}
		err = d.MarkFailed(reason, s.Now())
	} else {
		err = d.MarkSent(s.Now())
	}
	if err != nil {
		return d, err
	}
	if d, err = s.Drafts.SaveDraft(ctx, actor, d); err != nil {
		return d, err
	}
	if d.d.State != StateSent {
		return d, nil
	}
	if m.d.SentCopy == SentAppend {
		if _, err := s.IMAP.Append(ctx, l, m.d.SentFolder, msg, false); err != nil {
			slog.Warn("sent copy not filed", "draft", d.d.ID, "err", err)
		}
	}
	if d.d.Copy.UID != 0 {
		if err := s.IMAP.Remove(ctx, l, m.d.DraftsFolder, d.d.Copy); err != nil {
			slog.Warn("draft copy not removed after sending", "draft", d.d.ID, "err", err)
		}
	}
	return d, nil
}

// ReadAttachment returns one attachment of a received message, for an agent
// to look at.
func (s *Service) ReadAttachment(ctx context.Context, actor kernel.Actor, mailbox uuid.UUID, folder string, uid uint32, id string) (AttachmentFile, error) {
	return s.readAttachment(ctx, actor, mailbox, folder, uid, id, MaxInline)
}

func (s *Service) readAttachment(ctx context.Context, actor kernel.Actor, mailbox uuid.UUID, folder string, uid uint32, id string, max int64) (f AttachmentFile, err error) {
	folder = strings.TrimSpace(folder)
	if folder == "" {
		folder = "INBOX"
	}
	defer func() {
		s.Audit.Record(ctx, actor, "get_attachment", mailbox, folder+"/"+strconv.FormatUint(uint64(uid), 10)+"/"+id, err)
	}()
	if uid == 0 || strings.TrimSpace(id) == "" {
		return f, kernel.Fail(kernel.Invalid, "uid and attachment_id are required; take them from get_message")
	}
	_, l, err := s.open(ctx, actor, mailbox)
	if err != nil {
		return f, err
	}
	return s.IMAP.Attachment(ctx, l, folder, uid, id, max)
}

// Attach puts a file on a draft and refreshes its copy in Drafts.
func (s *Service) Attach(ctx context.Context, actor kernel.Actor, id uuid.UUID, version int64, name, contentType string, data []byte) (d *Draft, err error) {
	defer func() {
		s.draftChanged(actor, d)
		s.Audit.Record(ctx, actor, "add_attachment", mailboxOf(d), id.String(), err)
	}()
	limits, err := s.Operator.Limits(ctx)
	if err != nil {
		return nil, err
	}
	f, err := NewAttachment(s.NewID(), name, contentType, data, limits.Inline())
	if err != nil {
		return nil, err
	}
	return s.attachData(ctx, actor, id, version, f)
}

// ForwardAttachment puts an attachment of a received message on a draft.
func (s *Service) ForwardAttachment(ctx context.Context, actor kernel.Actor, id uuid.UUID, version int64, from uuid.UUID, folder string, uid uint32, attachment string) (d *Draft, err error) {
	limits, err := s.Operator.Limits(ctx)
	if err != nil {
		return nil, err
	}
	src, err := s.readAttachment(ctx, actor, from, folder, uid, attachment, limits.File)
	if err != nil {
		return nil, err
	}
	defer func() {
		s.draftChanged(actor, d)
		s.Audit.Record(ctx, actor, "forward_attachment", mailboxOf(d), id.String(), err)
	}()
	f, err := NewAttachment(s.NewID(), src.Name, src.Type, src.Data, limits.File)
	if err != nil {
		return nil, err
	}
	return s.attachData(ctx, actor, id, version, f)
}

func (s *Service) attachData(ctx context.Context, actor kernel.Actor, id uuid.UUID, version int64, f AttachmentFile) (*Draft, error) {
	return s.attach(ctx, actor, id, version, f.AttachmentInfo, func(d *Draft, _ Limits) (*Draft, error) {
		return s.Drafts.SaveDraftFiles(ctx, actor, d, []AttachmentFile{f}, nil)
	})
}

// attach adds the file to the draft, saves both with save and refreshes the
// copy in Drafts.
func (s *Service) attach(ctx context.Context, actor kernel.Actor, id uuid.UUID, version int64, f AttachmentInfo, save func(*Draft, Limits) (*Draft, error)) (*Draft, error) {
	d, err := s.loadDraft(ctx, actor, id, version)
	if err != nil {
		return nil, err
	}
	m, l, err := s.open(ctx, actor, d.d.MailboxID)
	if err != nil {
		return d, err
	}
	limits, err := s.Operator.Limits(ctx)
	if err != nil {
		return d, err
	}
	old := d.d.Copy
	if err := d.Attach(m, f, limits, s.Now()); err != nil {
		return d, err
	}
	if d, err = save(d, limits); err != nil {
		return d, err
	}
	return s.copyToDrafts(ctx, actor, m, l, d, old)
}

// Detach takes a file off a draft.
func (s *Service) Detach(ctx context.Context, actor kernel.Actor, id uuid.UUID, version int64, file uuid.UUID) (d *Draft, err error) {
	defer func() {
		s.draftChanged(actor, d)
		s.Audit.Record(ctx, actor, "remove_attachment", mailboxOf(d), id.String(), err)
	}()
	if d, err = s.loadDraft(ctx, actor, id, version); err != nil {
		return d, err
	}
	m, l, err := s.open(ctx, actor, d.d.MailboxID)
	if err != nil {
		return d, err
	}
	old := d.d.Copy
	if err := d.Detach(m, file, s.Now()); err != nil {
		return d, err
	}
	if d, err = s.Drafts.SaveDraftFiles(ctx, actor, d, nil, []uuid.UUID{file}); err != nil {
		return d, err
	}
	return s.copyToDrafts(ctx, actor, m, l, d, old)
}

// DraftFile returns one file of a draft, for the owner to look at.
func (s *Service) DraftFile(ctx context.Context, actor kernel.Actor, id, file uuid.UUID) (AttachmentFile, error) {
	d, err := s.loadDraft(ctx, actor, id, 0)
	if err != nil {
		return AttachmentFile{}, err
	}
	for _, a := range d.d.Attachments {
		if a.ID == file {
			if a.Link {
				return AttachmentFile{}, kernel.Fail(kernel.Invalid, "%q is behind a link; download it there", a.Name)
			}
			files, err := s.Drafts.DraftFiles(ctx, actor, id)
			if err != nil {
				return AttachmentFile{}, err
			}
			return AttachmentFile{AttachmentInfo: a, Data: files[file]}, nil
		}
	}
	return AttachmentFile{}, kernel.Fail(kernel.NotFound, "the draft has no attachment %s", file)
}
