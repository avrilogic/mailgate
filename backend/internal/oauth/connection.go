package oauth

import (
	"slices"
	"strings"
	"time"
	"unicode/utf8"
	"uuid"

	"mailgate/internal/kernel"
)

const maxMailboxes = 50

// ConnectionData is a connection as it is stored.
type ConnectionData struct {
	ID         uuid.UUID
	AccountID  uuid.UUID
	ClientID   string
	Version    int64
	Name       string
	Mailboxes  []uuid.UUID
	CreatedAt  time.Time
	LastUsedAt time.Time
	RevokedAt  time.Time
}

// Connection is one person's grant to one client: which of their mailboxes
// the client's agent may use. Revoked is final.
type Connection struct{ d ConnectionData }

// RestoreConnection rebuilds a stored connection; only stores call it.
func RestoreConnection(d ConnectionData) *Connection { return &Connection{d: d} }

// Data returns a copy.
func (c *Connection) Data() ConnectionData {
	d := c.d
	d.Mailboxes = slices.Clone(d.Mailboxes)
	return d
}

func cleanName(name string) (string, error) {
	name = strings.TrimSpace(name)
	if n := utf8.RuneCountInString(name); n < 1 || n > maxName {
		return "", kernel.Fail(kernel.Invalid, "the name must have 1 to %d characters", maxName)
	}
	return name, nil
}

func cleanMailboxes(ids []uuid.UUID) ([]uuid.UUID, error) {
	if len(ids) > maxMailboxes {
		return nil, kernel.Fail(kernel.Invalid, "at most %d mailboxes per connection", maxMailboxes)
	}
	list := make([]uuid.UUID, 0, len(ids))
	for _, id := range ids {
		if !slices.Contains(list, id) {
			list = append(list, id)
		}
	}
	return list, nil
}

// NewConnection grants a client access to mailboxes. Granting none is
// allowed: the agent then sees no mailbox until the person adds one.
func NewConnection(id, account uuid.UUID, client Client, name string, mailboxes []uuid.UUID, now time.Time) (*Connection, error) {
	if strings.TrimSpace(name) == "" {
		name = client.Name
	}
	name, err := cleanName(name)
	if err != nil {
		return nil, err
	}
	list, err := cleanMailboxes(mailboxes)
	if err != nil {
		return nil, err
	}
	return &Connection{ConnectionData{
		ID: id, AccountID: account, ClientID: client.ID, Version: 1, Name: name,
		Mailboxes: list, CreatedAt: now, LastUsedAt: now,
	}}, nil
}

// Active reports a connection that was not revoked.
func (c *Connection) Active() bool { return c.d.RevokedAt.IsZero() }

// Change renames it and sets its mailboxes.
func (c *Connection) Change(name string, mailboxes []uuid.UUID) error {
	if !c.Active() {
		return kernel.Fail(kernel.Precondition, "the connection is revoked; the agent must connect again")
	}
	name, err := cleanName(name)
	if err != nil {
		return err
	}
	list, err := cleanMailboxes(mailboxes)
	if err != nil {
		return err
	}
	c.d.Name, c.d.Mailboxes = name, list
	return nil
}

// Grant sets the mailboxes of a renewed authorization.
func (c *Connection) Grant(mailboxes []uuid.UUID, now time.Time) error {
	if err := c.Change(c.d.Name, mailboxes); err != nil {
		return err
	}
	c.d.LastUsedAt = now
	return nil
}

// Used notes that the connection got tokens.
func (c *Connection) Used(now time.Time) { c.d.LastUsedAt = now }

// Revoke ends the connection; its tokens stop working.
func (c *Connection) Revoke(now time.Time) error {
	if !c.Active() {
		return kernel.Fail(kernel.Precondition, "the connection is already revoked")
	}
	c.d.RevokedAt = now
	return nil
}

// Actor is who an agent with a token of this connection is.
func (c *Connection) Actor() kernel.Actor {
	return kernel.Actor{ID: c.d.AccountID, Connection: c.d.ID, Mailboxes: slices.Clone(c.d.Mailboxes)}
}
