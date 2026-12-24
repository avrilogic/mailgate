// Package account signs people in: accounts, passwords, sessions. This
// package is the core; SQL and protobuf live in the packages below it.
package account

import (
	"net/mail"
	"strings"
	"time"
	"unicode/utf8"
	"uuid"

	"mailgate/internal/kernel"
)

const (
	// MinPassword is the shortest password a person may choose.
	MinPassword = 12
	maxPassword = 200
	maxEmail    = 254
	maxName     = 80

	// SessionLength is how long a browser stays signed in.
	SessionLength = 30 * 24 * time.Hour
)

// Account is a person who can sign in, unless an admin disabled it.
type Account struct {
	ID           uuid.UUID
	Version      int64
	Email        string
	Name         string
	PasswordHash string
	Admin        bool
	CreatedAt    time.Time
	// DisabledAt is zero while the account is active.
	DisabledAt time.Time
}

// ErrDisabled is only for somebody who proved that the account is theirs.
// Everybody else must not learn that it exists.
var ErrDisabled = kernel.Fail(kernel.Forbidden, "this account is disabled; ask the administrator of this mailgate")

// Active reports whether the account may be used at all: by its person, by
// their agents, and for messages to their devices.
func (a Account) Active() bool { return a.DisabledAt.IsZero() }

// Disable shuts the account out. admins is the number of active admins,
// this account included if it is one: the last of them stays, or nobody
// could manage accounts any more.
func (a *Account) Disable(by kernel.Actor, admins int, now time.Time) error {
	if err := adminOnly(by); err != nil {
		return err
	}
	if !a.Active() {
		return kernel.Fail(kernel.Precondition, "the account is already disabled")
	}
	if a.Admin && admins <= 1 {
		return kernel.Fail(kernel.Precondition, "this is the last account that can manage others; make another admin first")
	}
	a.DisabledAt = now
	return nil
}

// Enable lets a disabled account in again.
func (a *Account) Enable(by kernel.Actor) error {
	if err := adminOnly(by); err != nil {
		return err
	}
	if a.Active() {
		return kernel.Fail(kernel.Precondition, "the account is not disabled")
	}
	a.DisabledAt = time.Time{}
	return nil
}

// Session is a signed-in browser. Only the hash of its token is stored.
type Session struct {
	TokenHash []byte
	AccountID uuid.UUID
	CreatedAt time.Time
	ExpiresAt time.Time
}

func cleanEmail(s string) (string, error) {
	s = strings.ToLower(strings.TrimSpace(s))
	if a, err := mail.ParseAddress(s); err != nil || a.Address != s || len(s) > maxEmail {
		return "", kernel.Fail(kernel.Invalid, "enter a valid e-mail address")
	}
	return s, nil
}

func cleanName(s string) (string, error) {
	s = strings.TrimSpace(s)
	if n := utf8.RuneCountInString(s); n < 1 || n > maxName {
		return "", kernel.Fail(kernel.Invalid, "name must have 1 to %d characters", maxName)
	}
	return s, nil
}

func checkNewPassword(s string) error {
	if n := utf8.RuneCountInString(s); n < MinPassword || n > maxPassword {
		return kernel.Fail(kernel.Invalid, "password must have %d to %d characters", MinPassword, maxPassword)
	}
	return nil
}
