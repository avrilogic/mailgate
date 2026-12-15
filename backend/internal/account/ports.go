package account

import (
	"context"
	"time"
	"uuid"
)

// Store keeps accounts and sessions. Every method is one transaction.
type Store interface {
	// Insert adds an account; kernel.Exists if the e-mail is taken.
	Insert(ctx context.Context, a Account) error
	// ByEmail and BySession return kernel.NotFound if there is none. An
	// expired session is none.
	ByEmail(ctx context.Context, email string) (Account, error)
	BySession(ctx context.Context, tokenHash []byte, now time.Time) (Account, error)
	List(ctx context.Context) ([]Account, error)
	// StartSession stores a session and forgets expired ones.
	StartSession(ctx context.Context, s Session) error
	EndSession(ctx context.Context, tokenHash []byte) error
	// SetPassword stores the hash and ends every session except keep.
	SetPassword(ctx context.Context, id uuid.UUID, hash string, keep []byte) error

	InsertInvitation(ctx context.Context, i Invitation) error
	ListInvitations(ctx context.Context) ([]Invitation, error)
	// DeleteInvitation removes an unused invitation; kernel.NotFound if
	// there is none.
	DeleteInvitation(ctx context.Context, id uuid.UUID) error
	InvitationByToken(ctx context.Context, tokenHash []byte) (Invitation, error)
	// Join adds an account in one transaction: it spends the invitation
	// (if any; kernel.Conflict if it was spent in the meantime), links the
	// Google identity (if any) and starts the session.
	Join(ctx context.Context, a Account, invitation uuid.UUID, google *Identity, s Session) error

	// ByGoogle finds the account linked to a Google subject.
	ByGoogle(ctx context.Context, subject string) (Account, error)
	// LinkGoogle links an identity; kernel.Exists if it belongs to somebody.
	LinkGoogle(ctx context.Context, account uuid.UUID, id Identity, now time.Time) error
	UnlinkGoogle(ctx context.Context, account uuid.UUID) error
	// GoogleOf returns the linked Google address, kernel.NotFound if none.
	GoogleOf(ctx context.Context, account uuid.UUID) (string, error)
}

// Identity is a verified Google account.
type Identity struct {
	Subject string
	Email   string
	Name    string
}

// Secrets makes and checks what must not be guessable. It is a port because
// it needs randomness and a slow hash from outside the standard library.
type Secrets interface {
	HashPassword(password string) string
	VerifyPassword(hash, password string) bool
	// NewPassword returns a first password to hand over.
	NewPassword() string
	// NewToken returns a session token; HashToken is what the store keeps.
	NewToken() string
	HashToken(token string) []byte
}
