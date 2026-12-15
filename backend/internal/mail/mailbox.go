// Package mail is the core of mailgate: mailboxes with their send levels,
// and (later) drafts with their way to the outbox. This package holds the
// rules and use cases; IMAP, SMTP, SQL, MCP and protobuf are in the packages
// below it.
package mail

import (
	"net/mail"
	"slices"
	"strings"
	"time"
	"unicode/utf8"
	"uuid"

	"mailgate/internal/kernel"
)

// Security says how a connection to a mail server is encrypted.
type Security string

const (
	// TLS from the first byte (IMAP 993, SMTP 465).
	TLS Security = "tls"
	// StartTLS upgrades a plain connection (IMAP 143, SMTP 587). Without the
	// upgrade mailgate does not log in.
	StartTLS Security = "starttls"
)

// Level says how far an agent may go with a mailbox.
type Level string

const (
	// LevelRead: read only.
	LevelRead Level = "read"
	// LevelDrafts: read and write drafts; nothing is sent.
	LevelDrafts Level = "drafts"
	// LevelApprove: drafts are sent after the owner approved them.
	LevelApprove Level = "approve"
	// LevelAllowlist: sent directly if every recipient is on the allowlist,
	// otherwise as LevelApprove.
	LevelAllowlist Level = "allowlist"
	// LevelDirect: every draft is sent at once, without approval, up to the
	// daily limit.
	LevelDirect Level = "direct"
)

var levels = []Level{LevelRead, LevelDrafts, LevelApprove, LevelAllowlist, LevelDirect}

const maxDailyLimit = 1000

// SentCopy says who files a sent message in the Sent folder.
type SentCopy string

const (
	// SentAppend: mailgate puts the copy there.
	SentAppend SentCopy = "append"
	// SentServer: the server does it itself (Gmail, some others).
	SentServer SentCopy = "server"
)

const (
	maxName      = 60
	maxHost      = 253
	maxAllowlist = 200
)

// Server is one mail server of a mailbox.
type Server struct {
	Host     string
	Port     int
	Security Security
}

func (s Server) clean(what string) (Server, error) {
	s.Host = strings.ToLower(strings.TrimSpace(s.Host))
	if s.Host == "" || len(s.Host) > maxHost || strings.ContainsAny(s.Host, " /:@") {
		return s, kernel.Fail(kernel.Invalid, "the %s server needs a host name such as mail.example.com", what)
	}
	if s.Port < 1 || s.Port > 65535 {
		return s, kernel.Fail(kernel.Invalid, "the %s port must be 1 to 65535", what)
	}
	if s.Security != TLS && s.Security != StartTLS {
		return s, kernel.Fail(kernel.Invalid, "the %s security must be tls or starttls", what)
	}
	return s, nil
}

// Settings are what the owner chooses for a mailbox.
type Settings struct {
	Name     string
	Address  string
	Username string
	IMAP     Server
	SMTP     Server
	Level    Level
	// Allowlist holds addresses ("a@example.com") and domains ("@example.com").
	Allowlist []string
	SentCopy  SentCopy
	// DailyLimit caps how many drafts go out without approval in 24 hours
	// (allowlist and direct); beyond it they wait for the owner. 0: no cap.
	DailyLimit int
	// DraftsFolder and SentFolder are found when the mailbox is checked;
	// the owner may change them.
	DraftsFolder string
	SentFolder   string
}

func (s Settings) clean() (Settings, error) {
	s.Name = strings.TrimSpace(s.Name)
	if n := utf8.RuneCountInString(s.Name); n < 1 || n > maxName {
		return s, kernel.Fail(kernel.Invalid, "the name must have 1 to %d characters", maxName)
	}
	addr, err := Address(s.Address)
	if err != nil {
		return s, err
	}
	s.Address = addr
	s.Username = strings.TrimSpace(s.Username)
	if s.Username == "" {
		s.Username = s.Address
	}
	if s.IMAP, err = s.IMAP.clean("IMAP"); err != nil {
		return s, err
	}
	if s.SMTP, err = s.SMTP.clean("SMTP"); err != nil {
		return s, err
	}
	if s.Level == "" {
		s.Level = LevelApprove
	}
	if !slices.Contains(levels, s.Level) {
		return s, kernel.Fail(kernel.Invalid, "the send level must be read, drafts, approve, allowlist or direct")
	}
	if s.SentCopy == "" {
		s.SentCopy = SentAppend
	}
	if s.SentCopy != SentAppend && s.SentCopy != SentServer {
		return s, kernel.Fail(kernel.Invalid, "the sent copy must be append or server")
	}
	if s.DailyLimit < 0 || s.DailyLimit > maxDailyLimit {
		return s, kernel.Fail(kernel.Invalid, "the daily limit must be 0 (none) to %d", maxDailyLimit)
	}
	if len(s.Allowlist) > maxAllowlist {
		return s, kernel.Fail(kernel.Invalid, "the allowlist may have at most %d entries", maxAllowlist)
	}
	list := make([]string, 0, len(s.Allowlist))
	for _, e := range s.Allowlist {
		e = strings.ToLower(strings.TrimSpace(e))
		switch {
		case e == "":
			continue
		case strings.HasPrefix(e, "@"):
			if len(e) < 4 || !strings.Contains(e, ".") || strings.Count(e, "@") > 1 {
				return s, kernel.Fail(kernel.Invalid, "%q is not a domain; write it as @example.com", e)
			}
		default:
			if e, err = Address(e); err != nil {
				return s, err
			}
		}
		if !slices.Contains(list, e) {
			list = append(list, e)
		}
	}
	s.Allowlist = list
	s.DraftsFolder = strings.TrimSpace(s.DraftsFolder)
	s.SentFolder = strings.TrimSpace(s.SentFolder)
	return s, nil
}

// Address checks one e-mail address and returns it in lower case without a
// display name.
func Address(s string) (string, error) {
	a, err := mail.ParseAddress(strings.TrimSpace(s))
	if err != nil || !strings.Contains(a.Address, "@") {
		return "", kernel.Fail(kernel.Invalid, "%q is not an e-mail address", s)
	}
	return strings.ToLower(a.Address), nil
}

// MailboxData is a mailbox as it is stored.
type MailboxData struct {
	ID        uuid.UUID
	AccountID uuid.UUID
	Version   int64
	Settings
	// Secret is the sealed app password; only the Vault opens it.
	Secret     []byte
	CheckedAt  time.Time
	CheckError string
	CreatedAt  time.Time
	UpdatedAt  time.Time
}

// Mailbox is the aggregate.
type Mailbox struct{ d MailboxData }

// RestoreMailbox rebuilds a stored mailbox; only stores call it.
func RestoreMailbox(d MailboxData) *Mailbox { return &Mailbox{d: d} }

// Data returns a copy of the values.
func (m *Mailbox) Data() MailboxData {
	d := m.d
	d.Allowlist = slices.Clone(d.Allowlist)
	return d
}

// NewMailbox makes a mailbox. The caller has checked the login and sealed
// the password.
func NewMailbox(id, owner uuid.UUID, s Settings, secret []byte, found Folders, now time.Time) (*Mailbox, error) {
	s, err := s.clean()
	if err != nil {
		return nil, err
	}
	m := &Mailbox{MailboxData{
		ID: id, AccountID: owner, Version: 1, Settings: s, Secret: secret,
		CreatedAt: now, UpdatedAt: now,
	}}
	m.Checked(found, nil, now)
	return m, nil
}

// NeedsCheck reports whether new settings change how mailgate logs in, so
// that they must be tried before they are saved.
func (m *Mailbox) NeedsCheck(s Settings, newPassword bool) bool {
	s, err := s.clean()
	if err != nil {
		return false // Change refuses it anyway
	}
	return newPassword || s.Username != m.d.Username || s.IMAP != m.d.IMAP || s.SMTP != m.d.SMTP
}

// Change replaces the settings; secret is nil to keep the password.
func (m *Mailbox) Change(s Settings, secret []byte, now time.Time) error {
	s, err := s.clean()
	if err != nil {
		return err
	}
	if s.DraftsFolder == "" {
		s.DraftsFolder = m.d.DraftsFolder
	}
	if s.SentFolder == "" {
		s.SentFolder = m.d.SentFolder
	}
	m.d.Settings, m.d.UpdatedAt = s, now
	if secret != nil {
		m.d.Secret = secret
	}
	return nil
}

// Folders are the special folders a check found; empty if none.
type Folders struct {
	Drafts string
	Sent   string
}

// Checked notes the result of a login test. Folders found fill only what the
// owner has not set.
func (m *Mailbox) Checked(found Folders, failure error, now time.Time) {
	m.d.CheckedAt = now
	m.d.CheckError = ""
	if failure != nil {
		m.d.CheckError = failure.Error()
		return
	}
	if m.d.DraftsFolder == "" {
		m.d.DraftsFolder = found.Drafts
	}
	if m.d.SentFolder == "" {
		m.d.SentFolder = found.Sent
	}
	if m.d.DraftsFolder == "" {
		m.d.DraftsFolder = "Drafts"
	}
	if m.d.SentFolder == "" {
		m.d.SentFolder = "Sent"
	}
}

// MayOrganize refuses moving, marking and deleting on a read-only mailbox.
func (m *Mailbox) MayOrganize() error {
	if m.d.Level == LevelRead {
		return kernel.Fail(kernel.Forbidden, "mailbox %q allows reading only; the owner can change its send level in mailgate under Mailboxes", m.d.Name)
	}
	return nil
}

// MayDraft refuses drafts on a read-only mailbox.
func (m *Mailbox) MayDraft() error {
	if m.d.Level == LevelRead {
		return kernel.Fail(kernel.Forbidden, "mailbox %q allows reading only; the owner can change its send level in mailgate under Mailboxes", m.d.Name)
	}
	return nil
}

// Decision is what happens to a draft that is to be sent.
type Decision int

const (
	// NeedsApproval: the owner must approve it first.
	NeedsApproval Decision = iota + 1
	// SendNow: the level lets it go without approval.
	SendNow
)

// SendDecision decides about a draft to the given recipients. sentToday is
// how many drafts of this mailbox went out without approval in the last 24
// hours; at the daily limit everything waits for the owner again.
func (m *Mailbox) SendDecision(recipients []string, sentToday int) (Decision, error) {
	direct := false
	switch m.d.Level {
	case LevelRead, LevelDrafts:
		return 0, kernel.Fail(kernel.Forbidden, "mailbox %q allows %s only; the owner can change its send level in mailgate under Mailboxes", m.d.Name, map[Level]string{LevelRead: "reading", LevelDrafts: "drafts"}[m.d.Level])
	case LevelAllowlist:
		direct = len(recipients) > 0 && m.allowed(recipients)
	case LevelDirect:
		direct = len(recipients) > 0
	}
	if direct && (m.d.DailyLimit == 0 || sentToday < m.d.DailyLimit) {
		return SendNow, nil
	}
	return NeedsApproval, nil
}

func (m *Mailbox) allowed(recipients []string) bool {
	for _, r := range recipients {
		r = strings.ToLower(r)
		_, domain, _ := strings.Cut(r, "@")
		if !slices.Contains(m.d.Allowlist, r) && !slices.Contains(m.d.Allowlist, "@"+domain) {
			return false
		}
	}
	return true
}
