// Package pg stores mailboxes in PostgreSQL. The SQL is in query.sql; this
// file translates between sqlc's rows and the core.
package pg

import (
	"context"
	"errors"
	"time"
	"uuid"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"

	"mailgate/internal/kernel"
	"mailgate/internal/mail"
)

// Store implements mail.Store.
type Store struct{ q *Queries }

var _ mail.Store = Store{}

// NewStore returns a store on the pool.
func NewStore(db *pgxpool.Pool) Store { return Store{q: New(db)} }

func orNull(t time.Time) *time.Time {
	if t.IsZero() {
		return nil
	}
	return &t
}

func orZero(t *time.Time) time.Time {
	if t == nil {
		return time.Time{}
	}
	return *t
}

func restore(r Mailbox) *mail.Mailbox {
	return mail.RestoreMailbox(mail.MailboxData{
		ID: r.ID, AccountID: r.AccountID, Version: r.Version,
		Settings: mail.Settings{
			Name: r.Name, Address: r.Address, Username: r.Username,
			IMAP:  mail.Server{Host: r.IMAPHost, Port: int(r.IMAPPort), Security: r.IMAPSecurity},
			SMTP:  mail.Server{Host: r.SMTPHost, Port: int(r.SMTPPort), Security: r.SMTPSecurity},
			Level: r.SendLevel, Allowlist: r.Allowlist, SentCopy: r.SentCopy, DailyLimit: int(r.DailyLimit),
			DraftsFolder: r.DraftsFolder, SentFolder: r.SentFolder,
		},
		Secret: r.Secret, CheckedAt: orZero(r.CheckedAt), CheckError: r.CheckError,
		CreatedAt: r.CreatedAt, UpdatedAt: r.UpdatedAt,
	})
}

func notFound() error { return kernel.Fail(kernel.NotFound, "there is no such mailbox") }
func changed() error {
	return kernel.Fail(kernel.Conflict, "the mailbox was changed in the meantime; reload it")
}

// InsertMailbox adds a mailbox.
func (s Store) InsertMailbox(ctx context.Context, m *mail.Mailbox) error {
	d := m.Data()
	return s.q.InsertMailbox(ctx, InsertMailboxParams{
		ID: d.ID, AccountID: d.AccountID, Version: d.Version, Name: d.Name, Address: d.Address, Username: d.Username,
		IMAPHost: d.IMAP.Host, IMAPPort: int32(d.IMAP.Port), IMAPSecurity: d.IMAP.Security,
		SMTPHost: d.SMTP.Host, SMTPPort: int32(d.SMTP.Port), SMTPSecurity: d.SMTP.Security,
		Secret: d.Secret, SendLevel: d.Level, Allowlist: nonNil(d.Allowlist), SentCopy: d.SentCopy,
		DraftsFolder: d.DraftsFolder, SentFolder: d.SentFolder,
		CheckedAt: orNull(d.CheckedAt), CheckError: d.CheckError, CreatedAt: d.CreatedAt, UpdatedAt: d.UpdatedAt,
		DailyLimit: int32(d.DailyLimit),
	})
}

func nonNil(s []string) []string {
	if s == nil {
		return []string{}
	}
	return s
}

// GetMailbox reads one mailbox of the actor.
func (s Store) GetMailbox(ctx context.Context, actor kernel.Actor, id uuid.UUID) (*mail.Mailbox, error) {
	r, err := s.q.GetMailbox(ctx, GetMailboxParams{ID: id, AccountID: actor.ID})
	if errors.Is(err, pgx.ErrNoRows) {
		return nil, notFound()
	}
	if err != nil {
		return nil, err
	}
	return restore(r), nil
}

// SaveMailbox writes the mailbox if nobody changed it since it was read.
func (s Store) SaveMailbox(ctx context.Context, actor kernel.Actor, m *mail.Mailbox) (*mail.Mailbox, error) {
	d := m.Data()
	r, err := s.q.SaveMailbox(ctx, SaveMailboxParams{
		ID: d.ID, AccountID: actor.ID, Version: d.Version, Name: d.Name, Address: d.Address, Username: d.Username,
		IMAPHost: d.IMAP.Host, IMAPPort: int32(d.IMAP.Port), IMAPSecurity: d.IMAP.Security,
		SMTPHost: d.SMTP.Host, SMTPPort: int32(d.SMTP.Port), SMTPSecurity: d.SMTP.Security,
		Secret: d.Secret, SendLevel: d.Level, Allowlist: nonNil(d.Allowlist), SentCopy: d.SentCopy,
		DraftsFolder: d.DraftsFolder, SentFolder: d.SentFolder,
		CheckedAt: orNull(d.CheckedAt), CheckError: d.CheckError, UpdatedAt: d.UpdatedAt,
		DailyLimit: int32(d.DailyLimit),
	})
	if errors.Is(err, pgx.ErrNoRows) {
		return nil, changed()
	}
	if err != nil {
		return nil, err
	}
	return restore(r), nil
}

// DeleteMailbox removes the mailbox if nobody changed it since it was read.
func (s Store) DeleteMailbox(ctx context.Context, actor kernel.Actor, m *mail.Mailbox) error {
	d := m.Data()
	rows, err := s.q.DeleteMailbox(ctx, DeleteMailboxParams{ID: d.ID, AccountID: actor.ID, Version: d.Version})
	if err == nil && rows == 0 {
		return changed()
	}
	return err
}

// ListMailboxes reads the actor's mailboxes by name.
func (s Store) ListMailboxes(ctx context.Context, actor kernel.Actor) ([]*mail.Mailbox, error) {
	rows, err := s.q.ListMailboxes(ctx, actor.ID)
	if err != nil {
		return nil, err
	}
	list := make([]*mail.Mailbox, len(rows))
	for i, r := range rows {
		list[i] = restore(r)
	}
	return list, nil
}
