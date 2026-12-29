// Package settings holds what an admin sets for the whole installation. The
// server's configuration gives the defaults; what is set here counts more,
// and at once.
package settings

import (
	"context"
	"time"
	"uuid"

	"mailgate/internal/kernel"
)

// mostAttachmentMB keeps a message in memory and within the time for sending.
const mostAttachmentMB = 100

// Values are the settings. Zero means: not set.
type Values struct {
	// MaxAttachmentMB is the largest file on a draft.
	MaxAttachmentMB int
}

func (v Values) check() error {
	if v.MaxAttachmentMB < 0 || v.MaxAttachmentMB > mostAttachmentMB {
		return kernel.Fail(kernel.Invalid, "the largest attachment must be 1 to %d MB", mostAttachmentMB)
	}
	return nil
}

// Data is what is stored.
type Data struct {
	// Version is 0 as long as nobody set anything.
	Version   int64
	Chosen    Values
	UpdatedAt time.Time
}

// Settings are the defaults and what an admin chose instead.
type Settings struct {
	d        Data
	defaults Values
}

// Restore puts them together.
func Restore(d Data, defaults Values) *Settings { return &Settings{d: d, defaults: defaults} }

// Data returns what is stored.
func (s *Settings) Data() Data { return s.d }

// Defaults are the values of the server's configuration.
func (s *Settings) Defaults() Values { return s.defaults }

// Effective are the values that count.
func (s *Settings) Effective() Values {
	v := s.d.Chosen
	if v.MaxAttachmentMB == 0 {
		v.MaxAttachmentMB = s.defaults.MaxAttachmentMB
	}
	return v
}

// Change replaces what was chosen. Only an admin may, never an agent.
func (s *Settings) Change(actor kernel.Actor, v Values, now time.Time) error {
	if err := MayManage(actor); err != nil {
		return err
	}
	if err := v.check(); err != nil {
		return err
	}
	s.d.Chosen, s.d.UpdatedAt = v, now
	return nil
}

// MayManage tells who sees and changes how the installation is set up.
func MayManage(actor kernel.Actor) error {
	if !actor.Admin || actor.Agent() {
		return kernel.Fail(kernel.Forbidden, "only an admin can do this")
	}
	return nil
}

// Store keeps the settings. They belong to nobody, so there is no actor.
type Store interface {
	// Get returns a zero Data if nothing was ever set.
	Get(ctx context.Context) (Data, error)
	// Save writes d if the stored version is still d.Version, otherwise
	// kernel.Conflict, and returns it with the new version.
	Save(ctx context.Context, d Data) (Data, error)
}

// Audit records what happened. It never fails the action.
type Audit interface {
	Record(ctx context.Context, actor kernel.Actor, action string, mailbox uuid.UUID, object string, err error)
}

// Service holds the use cases.
type Service struct {
	store    Store
	audit    Audit
	now      kernel.Clock
	defaults Values
}

// New checks the defaults; one that is missing or out of range is an error
// of the server's configuration.
func New(store Store, audit Audit, now kernel.Clock, defaults Values) (*Service, error) {
	if defaults.MaxAttachmentMB == 0 {
		return nil, kernel.Fail(kernel.Invalid, "the largest attachment must be 1 to %d MB", mostAttachmentMB)
	}
	if err := defaults.check(); err != nil {
		return nil, err
	}
	return &Service{store: store, audit: audit, now: now, defaults: defaults}, nil
}

// Get returns the settings, for the parts of mailgate that follow them.
func (s *Service) Get(ctx context.Context) (*Settings, error) {
	d, err := s.store.Get(ctx)
	if err != nil {
		return nil, err
	}
	return Restore(d, s.defaults), nil
}

// Change sets new values. version is the one the admin saw.
func (s *Service) Change(ctx context.Context, actor kernel.Actor, version int64, v Values) (x *Settings, err error) {
	defer func() { s.audit.Record(ctx, actor, "settings.update", uuid.Nil(), "", err) }()
	if x, err = s.Get(ctx); err != nil {
		return nil, err
	}
	if err := x.Change(actor, v, s.now()); err != nil {
		return nil, err
	}
	x.d.Version = version
	if x.d, err = s.store.Save(ctx, x.d); err != nil {
		return nil, err
	}
	return x, nil
}
