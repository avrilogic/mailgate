package account

import (
	"time"
	"uuid"

	"mailgate/internal/kernel"
)

// InvitationLength is how long an invitation link works.
const InvitationLength = 14 * 24 * time.Hour

// Invitation lets one person sign up. Only the hash of its token is stored;
// the link with the token is shown once.
type Invitation struct {
	ID        uuid.UUID
	TokenHash []byte
	CreatedBy uuid.UUID
	// Email is optional: set, only this address may sign up with it.
	Email     string
	CreatedAt time.Time
	ExpiresAt time.Time
	UsedAt    time.Time
	UsedBy    uuid.UUID
}

// NewInvitation makes an invitation.
func NewInvitation(id uuid.UUID, by kernel.Actor, tokenHash []byte, email string, now time.Time) (Invitation, error) {
	if err := adminOnly(by); err != nil {
		return Invitation{}, err
	}
	if email != "" {
		var err error
		if email, err = cleanEmail(email); err != nil {
			return Invitation{}, err
		}
	}
	return Invitation{ID: id, TokenHash: tokenHash, CreatedBy: by.ID, Email: email, CreatedAt: now, ExpiresAt: now.Add(InvitationLength)}, nil
}

// Use checks that the invitation may make an account for email.
func (i Invitation) Use(email string, now time.Time) error {
	if !i.UsedAt.IsZero() {
		return kernel.Fail(kernel.Precondition, "this invitation was already used; ask for a new one")
	}
	if !now.Before(i.ExpiresAt) {
		return kernel.Fail(kernel.Precondition, "this invitation has expired; ask for a new one")
	}
	if i.Email != "" && i.Email != email {
		return kernel.Fail(kernel.Forbidden, "this invitation is for another e-mail address")
	}
	return nil
}
