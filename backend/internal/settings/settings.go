// Package settings holds what an admin sets for the whole installation. The
// server's configuration gives the defaults; what is set here counts more,
// and at once.
package settings

import (
	"cmp"
	"context"
	"time"
	"uuid"

	"mailgate/internal/kernel"
)

const (
	// mostAttachmentMB keeps a message in memory and within the time for
	// sending.
	mostAttachmentMB = 100
	mostLinkGB       = 100
	mostDays         = 365
	mostSpaceGB      = 10_000
)

// Values are the settings. Zero means: not set.
type Values struct {
	// MaxAttachmentMB is the largest file inside a mail.
	MaxAttachmentMB int
	// ShareLinks sends larger files as a download link. The rest counts for
	// those.
	ShareLinks bool
	MaxLinkGB  int
	// KeepDays is how long a file is there, KeepAfterDays how long after
	// its first complete download.
	KeepDays      int
	KeepAfterDays int
	// SpaceGB is what all of them may take together.
	SpaceGB int
}

// linkDefaults count for files behind links unless an admin sets something
// else. The switch itself is off: whoever runs mailgate decides whether it
// serves files to strangers.
var linkDefaults = Values{MaxLinkGB: 2, KeepDays: 30, KeepAfterDays: 7, SpaceGB: 20}

func (v Values) check() error {
	for _, c := range []struct {
		value, most int
		what, unit  string
	}{
		{v.MaxAttachmentMB, mostAttachmentMB, "the largest attachment", "MB"},
		{v.MaxLinkGB, mostLinkGB, "the largest file behind a link", "GB"},
		{v.KeepDays, mostDays, "the time a file is kept", "days"},
		{v.KeepAfterDays, mostDays, "the time a file is kept after its download", "days"},
		{v.SpaceGB, mostSpaceGB, "the space for files behind links", "GB"},
	} {
		if c.value < 0 || c.value > c.most {
			return kernel.Fail(kernel.Invalid, "%s must be 1 to %d %s", c.what, c.most, c.unit)
		}
	}
	return nil
}

// or fills in what is not set.
func (v Values) or(d Values) Values {
	v.MaxAttachmentMB = cmp.Or(v.MaxAttachmentMB, d.MaxAttachmentMB)
	v.MaxLinkGB = cmp.Or(v.MaxLinkGB, d.MaxLinkGB)
	v.KeepDays = cmp.Or(v.KeepDays, d.KeepDays)
	v.KeepAfterDays = cmp.Or(v.KeepAfterDays, d.KeepAfterDays)
	v.SpaceGB = cmp.Or(v.SpaceGB, d.SpaceGB)
	return v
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
	canShare bool
}

// Restore puts them together. canShare: the server has a folder for files.
func Restore(d Data, defaults Values, canShare bool) *Settings {
	return &Settings{d: d, defaults: defaults, canShare: canShare}
}

// CanShare tells whether files can go out as links at all.
func (s *Settings) CanShare() bool { return s.canShare }

// Data returns what is stored.
func (s *Settings) Data() Data { return s.d }

// Defaults are the values of the server's configuration.
func (s *Settings) Defaults() Values { return s.defaults }

// Effective are the values that count.
func (s *Settings) Effective() Values {
	v := s.d.Chosen.or(s.defaults)
	v.ShareLinks = v.ShareLinks && s.canShare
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
	if v.ShareLinks && !s.canShare {
		return kernel.Fail(kernel.Precondition, "the server has no folder for files; set MAILGATE_FILES_DIR first")
	}
	if all := v.or(s.defaults); all.MaxLinkGB > all.SpaceGB {
		return kernel.Fail(kernel.Invalid, "a file of %d GB does not fit into %d GB for all files", all.MaxLinkGB, all.SpaceGB)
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
	canShare bool
}

// New checks the defaults; one that is missing or out of range is an error
// of the server's configuration. canShare: the server has a folder for files.
func New(store Store, audit Audit, now kernel.Clock, defaults Values, canShare bool) (*Service, error) {
	if defaults.MaxAttachmentMB == 0 {
		return nil, kernel.Fail(kernel.Invalid, "the largest attachment must be 1 to %d MB", mostAttachmentMB)
	}
	if err := defaults.check(); err != nil {
		return nil, err
	}
	return &Service{store: store, audit: audit, now: now, defaults: defaults.or(linkDefaults), canShare: canShare}, nil
}

// Get returns the settings, for the parts of mailgate that follow them.
func (s *Service) Get(ctx context.Context) (*Settings, error) {
	d, err := s.store.Get(ctx)
	if err != nil {
		return nil, err
	}
	return Restore(d, s.defaults, s.canShare), nil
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
