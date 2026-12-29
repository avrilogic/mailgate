package settings

import (
	"testing"
	"time"
	"uuid"

	"mailgate/internal/kernel"
)

func TestChange(t *testing.T) {
	admin := kernel.Actor{ID: uuid.NewV7(), Admin: true}
	s := Restore(Data{}, Values{MaxAttachmentMB: 15}, false)
	if got := s.Effective().MaxAttachmentMB; got != 15 {
		t.Errorf("nothing chosen: %d", got)
	}
	for _, bad := range []int{-1, 101} {
		if err := s.Change(admin, Values{MaxAttachmentMB: bad}, time.Time{}); !kernel.Is(err, kernel.Invalid) {
			t.Errorf("%d MB: %v", bad, err)
		}
	}
	for name, actor := range map[string]kernel.Actor{
		"no admin": {ID: uuid.NewV7()}, "an admin's agent": {ID: uuid.NewV7(), Admin: true, Connection: uuid.NewV7()},
	} {
		if err := s.Change(actor, Values{MaxAttachmentMB: 20}, time.Time{}); !kernel.Is(err, kernel.Forbidden) {
			t.Errorf("%s: %v", name, err)
		}
	}
	if err := s.Change(admin, Values{MaxAttachmentMB: 40}, time.Time{}); err != nil || s.Effective().MaxAttachmentMB != 40 {
		t.Errorf("chosen: %d %v", s.Effective().MaxAttachmentMB, err)
	}
	if err := s.Change(admin, Values{}, time.Time{}); err != nil || s.Effective().MaxAttachmentMB != 15 {
		t.Errorf("back to the default: %d %v", s.Effective().MaxAttachmentMB, err)
	}
	for _, bad := range []int{0, -1, 101} {
		if _, err := New(nil, nil, nil, Values{MaxAttachmentMB: bad}, false); err == nil {
			t.Errorf("a default of %d MB is allowed", bad)
		}
	}
}

func TestLinks(t *testing.T) {
	admin := kernel.Actor{ID: uuid.NewV7(), Admin: true}
	defaults := Values{MaxAttachmentMB: 15}.or(linkDefaults)
	s := Restore(Data{}, defaults, true)
	if s.Effective().ShareLinks {
		t.Error("links are on although nobody switched them on")
	}
	for name, bad := range map[string]Values{
		"101 GB":                 {MaxLinkGB: 101, SpaceGB: 200},
		"a year and a day":       {KeepDays: 366},
		"negative":               {KeepAfterDays: -1},
		"larger than the space":  {MaxLinkGB: 21},
		"space too small for it": {SpaceGB: 1},
	} {
		if err := s.Change(admin, bad, time.Time{}); !kernel.Is(err, kernel.Invalid) {
			t.Errorf("%s: %v", name, err)
		}
	}
	want := Values{MaxAttachmentMB: 15, ShareLinks: true, MaxLinkGB: 1, KeepDays: 14, KeepAfterDays: 7, SpaceGB: 20}
	if err := s.Change(admin, Values{ShareLinks: true, MaxLinkGB: 1, KeepDays: 14}, time.Time{}); err != nil || s.Effective() != want {
		t.Errorf("chosen: %+v %v", s.Effective(), err)
	}
	// The folder is gone: what was chosen stays, but does not count.
	if s := Restore(s.Data(), defaults, false); s.Effective().ShareLinks || !s.Data().Chosen.ShareLinks {
		t.Errorf("without a folder: %+v", s.Effective())
	}
	if err := Restore(Data{}, defaults, false).Change(admin, Values{ShareLinks: true}, time.Time{}); !kernel.Is(err, kernel.Precondition) {
		t.Errorf("switched on without a folder: %v", err)
	}
}
