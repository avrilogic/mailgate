package mail

import (
	"context"
	"strconv"
	"strings"
	"uuid"

	"mailgate/internal/kernel"
)

const (
	defaultLimit    = 20
	maxLimit        = 100
	defaultMaxChars = 20000
	maxChars        = 200000
	maxPassword     = 500
)

// Service holds the use cases. It loads, lets the aggregate decide, saves,
// and talks to mail servers only outside a transaction.
type Service struct {
	Store     Store
	Drafts    Drafts
	Uploads   Uploads
	Shared    SharedFiles
	Tokens    Tokens
	Vault     Vault
	IMAP      IMAP
	SMTP      SMTP
	Discovery Discovery
	Audit     Audit
	Operator  Operator
	// Files is nil if the server has no folder for them; Limits.Link is 0
	// then.
	Files Files
	// FilesURL is the start of every link to a file; its token follows.
	FilesURL string
	// Notifier and Changes are optional.
	Notifier Notifier
	Changes  Changes
	Now      kernel.Clock
	NewID    kernel.IDs
}

// Suggest proposes server settings for an address.
func (s *Service) Suggest(ctx context.Context, address string) (Suggestion, error) {
	addr, err := Address(address)
	if err != nil {
		return Suggestion{}, err
	}
	return s.Discovery.Suggest(ctx, addr)
}

func checkPassword(p string) error {
	if p == "" || len(p) > maxPassword {
		return kernel.Fail(kernel.Invalid, "the password must have 1 to %d characters", maxPassword)
	}
	return nil
}

func login(st Settings, password string) Login {
	return Login{Address: st.Address, Username: st.Username, Password: password, IMAP: st.IMAP, SMTP: st.SMTP}
}

// check logs in to both servers.
func (s *Service) check(ctx context.Context, l Login) (Folders, error) {
	found, err := s.IMAP.Check(ctx, l)
	if err != nil {
		return Folders{}, err
	}
	return found, s.SMTP.Check(ctx, l)
}

// Test tries settings and a password without saving anything.
func (s *Service) Test(ctx context.Context, actor kernel.Actor, st Settings, password string) (Folders, error) {
	st, err := st.clean()
	if err != nil {
		return Folders{}, err
	}
	if err := checkPassword(password); err != nil {
		return Folders{}, err
	}
	return s.check(ctx, login(st, password))
}

// Create checks the login and saves the mailbox. A mailbox that cannot log
// in is not saved.
func (s *Service) Create(ctx context.Context, actor kernel.Actor, st Settings, password string) (*Mailbox, error) {
	if actor.Agent() {
		return nil, kernel.Fail(kernel.Forbidden, "only the owner can add mailboxes")
	}
	st, err := st.clean()
	if err != nil {
		return nil, err
	}
	if err := checkPassword(password); err != nil {
		return nil, err
	}
	found, err := s.check(ctx, login(st, password))
	if err != nil {
		return nil, err
	}
	id := s.NewID()
	sealed, err := s.Vault.Seal(id, password)
	if err != nil {
		return nil, err
	}
	m, err := NewMailbox(id, actor.ID, st, sealed, found, s.Now())
	if err != nil {
		return nil, err
	}
	if err := s.Store.InsertMailbox(ctx, m); err != nil {
		return nil, err
	}
	s.Audit.Record(ctx, actor, "mailbox.create", id, "", nil)
	s.mailboxChanged(actor, id)
	return m, nil
}

// Update changes settings; an empty password keeps the old one. Changes of
// how to log in are tried first.
func (s *Service) Update(ctx context.Context, actor kernel.Actor, id uuid.UUID, version int64, st Settings, password string) (*Mailbox, error) {
	if actor.Agent() {
		return nil, kernel.Fail(kernel.Forbidden, "only the owner can change mailboxes")
	}
	m, err := s.load(ctx, actor, id, version)
	if err != nil {
		return nil, err
	}
	var sealed []byte
	if password != "" {
		if err := checkPassword(password); err != nil {
			return nil, err
		}
		if sealed, err = s.Vault.Seal(id, password); err != nil {
			return nil, err
		}
	}
	check := m.NeedsCheck(st, password != "")
	if err := m.Change(st, sealed, s.Now()); err != nil {
		return nil, err
	}
	if check {
		if password == "" {
			if password, err = s.Vault.Open(id, m.d.Secret); err != nil {
				return nil, err
			}
		}
		found, err := s.check(ctx, login(m.d.Settings, password))
		if err != nil {
			return nil, err
		}
		m.Checked(found, nil, s.Now())
	}
	saved, err := s.Store.SaveMailbox(ctx, actor, m)
	s.Audit.Record(ctx, actor, "mailbox.update", id, "", err)
	s.mailboxChanged(actor, id)
	return saved, err
}

// Delete removes a mailbox.
func (s *Service) Delete(ctx context.Context, actor kernel.Actor, id uuid.UUID, version int64) error {
	if actor.Agent() {
		return kernel.Fail(kernel.Forbidden, "only the owner can remove mailboxes")
	}
	m, err := s.load(ctx, actor, id, version)
	if err != nil {
		return err
	}
	err = s.Store.DeleteMailbox(ctx, actor, m)
	s.Audit.Record(ctx, actor, "mailbox.delete", id, "", err)
	s.mailboxChanged(actor, id)
	return err
}

// Get returns one mailbox the actor may use.
func (s *Service) Get(ctx context.Context, actor kernel.Actor, id uuid.UUID) (*Mailbox, error) {
	if !actor.MayUse(id) {
		return nil, kernel.Fail(kernel.NotFound, "there is no such mailbox")
	}
	return s.Store.GetMailbox(ctx, actor, id)
}

// List returns the mailboxes the actor may use, by name.
func (s *Service) List(ctx context.Context, actor kernel.Actor) ([]*Mailbox, error) {
	all, err := s.Store.ListMailboxes(ctx, actor)
	if err != nil {
		return nil, err
	}
	list := all[:0]
	for _, m := range all {
		if actor.MayUse(m.d.ID) {
			list = append(list, m)
		}
	}
	if actor.Agent() {
		s.Audit.Record(ctx, actor, "list_mailboxes", uuid.Nil(), "", nil)
	}
	return list, nil
}

func (s *Service) load(ctx context.Context, actor kernel.Actor, id uuid.UUID, version int64) (*Mailbox, error) {
	m, err := s.Get(ctx, actor, id)
	if err != nil {
		return nil, err
	}
	if m.d.Version != version {
		return nil, kernel.Fail(kernel.Conflict, "the mailbox was changed in the meantime; reload it")
	}
	return m, nil
}

// open loads a mailbox for reading and its login.
func (s *Service) open(ctx context.Context, actor kernel.Actor, id uuid.UUID) (*Mailbox, Login, error) {
	m, err := s.Get(ctx, actor, id)
	if err != nil {
		return nil, Login{}, err
	}
	password, err := s.Vault.Open(id, m.d.Secret)
	if err != nil {
		return nil, Login{}, err
	}
	return m, login(m.d.Settings, password), nil
}

// Folders lists the folders of a mailbox.
func (s *Service) Folders(ctx context.Context, actor kernel.Actor, id uuid.UUID) (list []Folder, err error) {
	defer func() { s.Audit.Record(ctx, actor, "list_folders", id, "", err) }()
	_, l, err := s.open(ctx, actor, id)
	if err != nil {
		return nil, err
	}
	return s.IMAP.Folders(ctx, l)
}

// Search finds messages in one folder, newest first.
func (s *Service) Search(ctx context.Context, actor kernel.Actor, id uuid.UUID, q Query) (list []Summary, err error) {
	defer func() { s.Audit.Record(ctx, actor, "search_messages", id, q.Folder, err) }()
	q.Folder = strings.TrimSpace(q.Folder)
	if q.Folder == "" {
		q.Folder = "INBOX"
	}
	if q.Limit < 0 || q.Limit > maxLimit {
		return nil, kernel.Fail(kernel.Invalid, "limit must be 1 to %d", maxLimit)
	}
	if q.Limit == 0 {
		q.Limit = defaultLimit
	}
	if !q.Since.IsZero() && !q.Before.IsZero() && !q.Since.Before(q.Before) {
		return nil, kernel.Fail(kernel.Invalid, "since must be before before")
	}
	_, l, err := s.open(ctx, actor, id)
	if err != nil {
		return nil, err
	}
	return s.IMAP.Search(ctx, l, q)
}

// Read returns one message.
func (s *Service) Read(ctx context.Context, actor kernel.Actor, id uuid.UUID, folder string, uid uint32, limit int) (msg Message, err error) {
	folder = strings.TrimSpace(folder)
	if folder == "" {
		folder = "INBOX"
	}
	defer func() {
		s.Audit.Record(ctx, actor, "get_message", id, folder+"/"+strconv.FormatUint(uint64(uid), 10), err)
	}()
	if uid == 0 {
		return Message{}, kernel.Fail(kernel.Invalid, "uid is required; take it from search_messages")
	}
	if limit < 0 || limit > maxChars {
		return Message{}, kernel.Fail(kernel.Invalid, "max_chars must be 1 to %d", maxChars)
	}
	if limit == 0 {
		limit = defaultMaxChars
	}
	_, l, err := s.open(ctx, actor, id)
	if err != nil {
		return Message{}, err
	}
	return s.IMAP.Message(ctx, l, folder, uid, limit)
}

func (s *Service) draftChanged(actor kernel.Actor, d *Draft) {
	if s.Changes != nil && d != nil {
		s.Changes.DraftChanged(actor.ID, d.d.ID)
	}
}

func (s *Service) mailboxChanged(actor kernel.Actor, id uuid.UUID) {
	if s.Changes != nil {
		s.Changes.MailboxChanged(actor.ID, id)
	}
}
