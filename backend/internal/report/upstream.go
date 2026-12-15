package report

import (
	"context"
	"slices"
	"strings"

	"mailgate/internal/kernel"
)

// Role is who may send a report to the author of mailgate.
type Role string

const (
	Guests Role = "guests"
	Users  Role = "users"
	Admins Role = "admins"
)

// Target is where a report goes.
type Target string

const (
	// Operator: the postgate of whoever runs this installation.
	Operator Target = "operator"
	// Author: the outpost of mailgate's author.
	Author Target = "author"
)

// Info names what an installation tells the author about itself.
type Info string

const (
	InfoVersion  Info = "version"
	InfoPlatform Info = "platform"
	InfoInstance Info = "instance"
	InfoContact  Info = "contact"
)

// Upstream is the author's outpost.
type Upstream interface {
	Submit(ctx context.Context, r Report, m Meta, info map[string]string) (Ticket, error)
	// States returns the state of tickets this installation sent.
	States(ctx context.Context, ticketIDs []string) ([]State, error)
}

// UpstreamSettings are the operator's choices.
type UpstreamSettings struct {
	// Who may send: guests include users, users include admins.
	Reporters Role
	// Info is what goes along; values for each are filled by the wiring.
	Info map[Info]string
}

// mayReport applies the role rule. mailgate has no guests: everybody is
// signed in, so guests and users mean the same here.
func (u UpstreamSettings) mayReport(actor kernel.Actor) bool {
	switch u.Reporters {
	case Guests, Users:
		return true
	default:
		return actor.Admin
	}
}

// ParseInfo reads a list such as "version,platform".
func ParseInfo(list string) ([]Info, error) {
	var out []Info
	for p := range strings.SplitSeq(list, ",") {
		i := Info(strings.ToLower(strings.TrimSpace(p)))
		if i == "" {
			continue
		}
		if !slices.Contains([]Info{InfoVersion, InfoPlatform, InfoInstance, InfoContact}, i) {
			return nil, kernel.Fail(kernel.Invalid, "unknown upstream info %q; use version, platform, instance, contact", i)
		}
		out = append(out, i)
	}
	return out, nil
}
